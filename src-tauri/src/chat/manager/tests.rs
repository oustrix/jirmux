use super::*;
use crate::chat::agent;
use crate::chat::model::Window;
use crate::chat::process::tests::fake_claude;
use crate::testing::gone;

struct Fake {
    dir: PathBuf,
    bin: PathBuf,
    updates: Mutex<mpsc::Sender<ChatUpdate>>,
    known: Mutex<HashMap<String, Known>>,
    modes: Mutex<HashMap<String, SavedMode>>,
    models: Mutex<HashMap<String, SavedModel>>,
    rules: Mutex<HashMap<String, Vec<String>>>,
    limits: Mutex<Vec<Limits>>,
    told: Mutex<Vec<ActiveChat>>,
    agents: Mutex<HashMap<String, AgentChat>>,
    /// The records of agents can be neither read nor saved.
    unreadable: std::sync::atomic::AtomicBool,
    /// `None`: a turn started.
    turns: Mutex<Vec<(String, Option<TurnEnd>)>>,
    /// The turn that was started and not ended.
    open: Mutex<Option<u64>>,
    /// `save_mode` fails.
    no_modes: std::sync::atomic::AtomicBool,
    /// `hide` fails.
    stuck: std::sync::atomic::AtomicBool,
}

impl Host for Fake {
    fn known(&self, id: &str) -> Option<Known> {
        lock(&self.known).get(id).cloned()
    }
    fn transcript(&self, id: &str, _cwd: &Path) -> Option<PathBuf> {
        Some(self.dir.join(format!("{id}.jsonl"))).filter(|p| p.is_file())
    }
    fn task_dir(&self, key: &str) -> PathBuf {
        self.dir.join("wt").join(key)
    }
    fn launch(
        &self,
        _id: &str,
        agent: Option<&AgentChat>,
        _i: &Issue,
        _cwd: &Path,
    ) -> Result<Launch, ChatError> {
        if !self.bin.is_file() {
            return Err(ChatError::new("not_found", "claude not found"));
        }
        Ok(Launch {
            bin: self.bin.clone(),
            env: BTreeMap::from([("OUT".into(), self.dir.to_string_lossy().into())]),
            context: ChatContext::default(),
            agent: agent.map(|a| agent::launch(a, "{}", "atlassian", &[]).unwrap()),
        })
    }
    fn agent(&self, id: &str) -> Result<Option<AgentChat>, ChatError> {
        self.readable()?;
        Ok(lock(&self.agents).get(id).cloned())
    }
    fn save_agent(&self, id: &str, chat: &AgentChat) -> Result<(), ChatError> {
        self.readable()?;
        lock(&self.agents).insert(id.into(), chat.clone());
        Ok(())
    }
    fn turn_started(&self, chat: &str, turn: u64) {
        *lock(&self.open) = Some(turn);
        lock(&self.turns).push((chat.into(), None));
    }
    fn turn_ended(&self, end: TurnEnd) {
        if let Some(turn) = lock(&self.open).take() {
            assert_eq!(end.turn, turn);
        }
        assert!(lock(&self.turns).iter().all(|(chat, other)| {
            *chat != end.chat || other.as_ref().is_none_or(|e| e.turn < end.turn)
        }));
        lock(&self.turns).push((end.chat.clone(), Some(end)));
    }
    fn saved_mode(&self, id: &str) -> Option<SavedMode> {
        lock(&self.modes).get(id).cloned()
    }
    fn save_mode(&self, id: &str, mode: &SavedMode) -> Result<(), ChatError> {
        if self.no_modes.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ChatError::new("error", "disk full"));
        }
        lock(&self.modes).insert(id.into(), mode.clone());
        Ok(())
    }
    fn saved_model(&self, id: &str) -> Option<SavedModel> {
        lock(&self.models).get(id).cloned()
    }
    fn save_model(&self, id: &str, model: &SavedModel) {
        lock(&self.models).insert(id.into(), model.clone());
    }
    fn saved_rules(&self, id: &str) -> Vec<String> {
        lock(&self.rules).get(id).cloned().unwrap_or_default()
    }
    fn save_rules(&self, id: &str, rules: &[String]) {
        lock(&self.rules).insert(id.into(), rules.to_vec());
    }
    fn limits(&self, limits: Limits) {
        lock(&self.limits).push(limits);
    }
    fn hide(&self, id: &str) -> Result<(), ChatError> {
        if self.stuck.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ChatError::new("error", "disk full"));
        }
        lock(&self.known).remove(id);
        Ok(())
    }
    fn emit(&self, u: &ChatUpdate) {
        let _ = lock(&self.updates).send(u.clone());
    }
    fn title(&self, _id: &str, _key: &str) -> Option<String> {
        None
    }
    fn notify(&self, chat: &ActiveChat) {
        lock(&self.told).push(chat.clone());
    }
}

impl Fake {
    fn readable(&self) -> Result<(), ChatError> {
        if self.unreadable.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ChatError::new("error", "unreadable"));
        }
        Ok(())
    }
}

struct Fx {
    m: Arc<Manager>,
    host: Arc<Fake>,
    rx: mpsc::Receiver<ChatUpdate>,
    _dir: tempfile::TempDir,
}

/// Helpers for the fake: `rec` records the message like Claude Code does,
/// `started` says that it was read, `ok`/`ask` print the usual events. `read` skips what jirmux asks about the
/// model and the context; `command read` does not.
const LIB: &str = r#"
echo "$@" >> "$OUT/args"; echo x >> "$OUT/starts"
all="$*"; id=${all##* }
read() { while command read -r line; do case "$line" in *get_settings*|*get_context_usage*) ;; *) eval "$2=\$line"; return 0;; esac; done; eval "$2="; return 1; }
rec() { printf '%s\n' "$1" >> "$OUT/$id.jsonl"; }
started() { u=${1#*\"uuid\":\"}; echo '{"type":"command_lifecycle","state":"started","command_uuid":"'${u%%\"*}'"}'; }
ok() { echo '{"type":"result","subtype":"success","is_error":false}'; }
stopped() { echo '{"type":"result","subtype":"error_during_execution","is_error":true}'; }
say() { printf '{"type":"assistant","message":{"id":"%s","content":[{"type":"text","text":"%s"}]}}\n' "$1" "$2"; }
ask() { printf '{"type":"control_request","request_id":"%s","request":{"subtype":"can_use_tool","tool_name":"%s","tool_use_id":"%s","input":%s,"description":"d"%s}}\n' "$1" "$2" "$3" "$4" "${5:+,\"permission_suggestions\":$5}"; }
"#;

fn fx(body: &str) -> Fx {
    fx_with(body, STOP_TIMEOUT)
}

fn fx_with(body: &str, stop_timeout: Duration) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_claude(dir.path(), &format!("{LIB}\n{body}"));
    let (tx, rx) = mpsc::channel();
    let host = Arc::new(Fake {
        dir: dir.path().to_path_buf(),
        bin,
        updates: Mutex::new(tx),
        known: Mutex::default(),
        modes: Mutex::default(),
        models: Mutex::default(),
        rules: Mutex::default(),
        limits: Mutex::default(),
        told: Mutex::default(),
        agents: Mutex::default(),
        unreadable: Default::default(),
        turns: Mutex::default(),
        open: Mutex::default(),
        no_modes: Default::default(),
        stuck: Default::default(),
    });
    let m = Arc::new(Manager::with_stop_timeout(host.clone(), stop_timeout));
    Fx {
        m,
        host,
        rx,
        _dir: dir,
    }
}

fn issue(key: &str) -> Issue {
    serde_json::from_value(serde_json::json!({
        "key": key, "summary": "S", "status": "Open",
    }))
    .unwrap()
}

impl Fx {
    fn chat(&self) -> String {
        self.m.create("K-1")
    }
    fn send(&self, id: &str, text: &str) -> Result<(), ChatError> {
        self.m.send(id, &issue("K-1"), text)
    }
    /// Waits for an update in `state`; returns it.
    fn until(&self, state: ChatState) -> ChatUpdate {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let u = self.rx.recv_timeout(left).expect("no such state");
            if u.meta.state == state {
                return u;
            }
        }
    }
    /// As if nothing had happened in any chat for long.
    fn stop_idle(&self, id: &str) {
        // An update leaves while the reader still holds the chat, and a
        // chat that is held is skipped.
        drop(lock(&*self.m.get(id).unwrap()));
        self.m.stop_idle(Duration::ZERO);
    }
    fn snap(&self, id: &str) -> ChatSnapshot {
        self.m.snapshot(id, 200).unwrap()
    }
    fn eventually(&self, what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < end, "never: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Waits until the file has `n` lines.
    fn lines_of(&self, name: &str, n: usize) {
        self.eventually(name, || self.file(name).lines().count() >= n);
    }
    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.host.dir.join(name)).unwrap_or_default()
    }
    fn open_request(&self, id: &str) -> String {
        self.snap(id)
            .items
            .iter()
            .find_map(|i| match i {
                Item::Request { id, open: true, .. } => Some(id.clone()),
                _ => None,
            })
            .expect("no open request")
    }
}

const LOOP_OK: &str = r#"while read -r l; do rec "$l"; case "$l" in *'"type":"user"'*) started "$l"; say m$((n=n+1)) hi; ok;; esac; done"#;

#[test]
fn turn_goes_working_to_finished_and_the_process_stays() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    assert_eq!(f.snap(&id).meta.state, ChatState::NotRunning);
    f.send(&id, " Hello ").unwrap();
    assert_eq!(f.until(ChatState::Working).items.len(), 1);
    f.until(ChatState::Finished);
    f.send(&id, "Again").unwrap();
    f.until(ChatState::Finished);
    let s = f.snap(&id);
    assert_eq!(s.items.len(), 4);
    assert!(matches!(&s.items[0], Item::User { text, .. } if text == "Hello"));
    assert_eq!(f.file("starts").lines().count(), 1);
    assert!(f.file("args").contains(&format!("--session-id {id}")));
    // Updates are numbered without gaps.
    assert_eq!(f.m.snapshot(&id, 1).unwrap().items.len(), 1);
    assert!(f.m.snapshot(&id, 1).unwrap().from > 0);
}

#[test]
fn updates_are_numbered_without_gaps() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    let mut seq = f.snap(&id).seq;
    f.send(&id, "x").unwrap();
    loop {
        let u = f.rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(u.seq, seq + 1);
        seq = u.seq;
        if u.meta.state == ChatState::Finished {
            break;
        }
    }
    assert_eq!(f.snap(&id).seq, seq);
}

#[test]
fn double_send_starts_one_process() {
    let f = fx("read -r l; rec \"$l\"; sleep 30");
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    assert_eq!(f.send(&id, "  ").unwrap_err().code, "error");
    f.lines_of("starts", 1);
    assert_eq!(f.m.pids().len(), 1);
    assert_eq!(f.file("starts").lines().count(), 1);
    assert_eq!(f.snap(&id).items.len(), 1);
    assert_eq!(f.m.busy(), 1);
}

/// Announces what happens to queued messages like Claude Code does; `$q`
/// holds the ids that wait. The texts of messages direct it: `ask` asks for
/// a permission, `step` reads what waits, `end` ends the turn, `die` exits.
/// With the file `mute` cancels get no answer, with `refuse` a refusal.
const QUEUE: &str = r#"
life() { printf '{"type":"command_lifecycle","command_uuid":"%s","state":"%s"}\n' "$1" "$2"; }
uuid_of() { u=${1#*\"$2\":\"}; u=${u%%\"*}; }
q=""; turn=""
while read -r l; do printf '%s\n' "$l" >> "$OUT/in"
case "$l" in
*cancel_async_message*) uuid_of "$l" message_uuid
  [ -f "$OUT/refuse" ] && printf '{"type":"control_response","response":{"subtype":"success","request_id":"cancel:%s","response":{"cancelled":false}}}\n' "$u"
  case "$q" in *$u*) [ -f "$OUT/mute" ] || { q=${q/$u/}; life $u cancelled; };; esac;;
*'"interrupt"'*) for u in $q; do life $u cancelled; done; q=""; turn=""; stopped;;
*'"behavior":"deny"'*) turn=""; stopped; for u in $q; do life $u started; turn=1; done; q="";;
*'"type":"user"'*) uuid_of "$l" uuid
  if [ -z "$turn" ]; then turn=1; rec "$l"; life $u queued; life $u started; case "$l" in *ask*) ask r1 Bash t1 '{"command":"make x"}';; esac
  else q="$q $u"; life $u queued
  case "$l" in *step*) for u in $q; do life $u started; done; q="";; *end*) ok; for u in $q; do life $u started; done; q=""; ok; turn="";; *die*) exit 3;; esac; fi;;
esac; done"#;

impl Fx {
    fn queue(&self, id: &str) -> Vec<(String, bool)> {
        let queue = self.snap(id).meta.queue;
        queue.into_iter().map(|q| (q.text, q.held)).collect()
    }
    fn sent(&self, id: &str) -> Vec<String> {
        let items = self.snap(id).items;
        let texts = items.into_iter().filter_map(|i| match i {
            Item::User { text, .. } => Some(text),
            _ => None,
        });
        texts.collect()
    }
    fn queued_id(&self, id: &str, at: usize) -> String {
        self.snap(id).meta.queue[at].id.clone()
    }
}

fn waiting(text: &str) -> (String, bool) {
    (text.into(), false)
}
fn held(text: &str) -> (String, bool) {
    (text.into(), true)
}

#[test]
fn a_message_during_a_turn_waits_until_claude_reads_it() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    assert_eq!(f.queue(&id), [waiting("two")]);
    assert_eq!(f.sent(&id), ["one"]);
    // `/clear` is refused here too.
    assert_eq!(f.send(&id, "/clear").unwrap_err().code, "new_chat");
    f.send(&id, "step").unwrap();
    f.eventually("read", || f.queue(&id).is_empty());
    assert_eq!(f.sent(&id), ["one", "two", "step"]);
    assert_eq!(f.snap(&id).meta.state, ChatState::Working);
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn a_waiting_message_starts_the_next_turn() {
    // The next turn is a slash command: it has no `message_start`.
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "end").unwrap();
    f.until(ChatState::Finished);
    let u = f.until(ChatState::Working);
    assert!(matches!(&u.items[0].item, Item::User { text, .. } if text == "end"));
    f.until(ChatState::Finished);
}

#[test]
fn stop_gives_waiting_messages_back() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    f.send(&id, "three").unwrap();
    f.m.stop(&id).unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.queue(&id), [held("two"), held("three")]);
    assert_eq!((f.m.busy(), f.m.unfinished()), (0, 1));

    // A new message goes first; the held ones still wait for the user.
    f.send(&id, "new").unwrap();
    assert_eq!(f.queue(&id), [held("two"), held("three")]);
    f.m.send_held(&id, &issue("K-1")).unwrap();
    assert_eq!(f.queue(&id), [waiting("two"), waiting("three")]);
    f.send(&id, "step").unwrap();
    f.eventually("read", || f.queue(&id).is_empty());
    assert_eq!(f.sent(&id), ["one", "new", "two", "three", "step"]);
}

#[test]
fn deny_takes_waiting_messages_back_first() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "ask").unwrap();
    f.until(ChatState::NeedsYou);
    f.send(&id, "two").unwrap();
    f.m.answer(&id, "perm:t1", Answer::Deny).unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.queue(&id), [held("two")]);
    assert_eq!(f.sent(&id), ["ask"]);
}

#[test]
fn a_dead_process_loses_no_waiting_message() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    f.send(&id, "die").unwrap();
    f.until(ChatState::Failed);
    assert_eq!(f.queue(&id), [held("two"), held("die")]);
    // The first starts a turn in a new process, the second waits in it.
    f.m.unqueue(&id, &f.queued_id(&id, 1)).unwrap();
    f.m.send_held(&id, &issue("K-1")).unwrap();
    assert!(f.queue(&id).is_empty());
    assert_eq!(f.sent(&id), ["one", "two"]);
    f.lines_of("starts", 2);
}

#[test]
fn unqueue_takes_a_message_back() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    f.send(&id, "three").unwrap();
    let two = f.queued_id(&id, 0);
    f.m.unqueue(&id, &two).unwrap();
    assert_eq!(f.queue(&id), [waiting("three")]);
    assert_eq!(f.m.unqueue(&id, &two).unwrap_err().code, "taken");
    f.send(&id, "step").unwrap();
    f.eventually("read", || f.queue(&id).is_empty());
    assert_eq!(f.sent(&id), ["one", "three", "step"]);
}

#[test]
fn unqueue_says_when_claude_was_faster() {
    let f = fx(QUEUE);
    std::fs::write(f.host.dir.join("mute"), "").unwrap();
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    let two = f.queued_id(&id, 0);
    std::thread::scope(|s| {
        let taking = s.spawn(|| f.m.unqueue(&id, &two));
        f.eventually("asked", || f.file("in").contains("cancel_async_message"));
        f.send(&id, "step").unwrap();
        assert_eq!(taking.join().unwrap().unwrap_err().code, "taken");
    });
    // "two" is announced before "step".
    f.eventually("read", || f.queue(&id).is_empty());
    assert_eq!(f.sent(&id), ["one", "two", "step"]);

    // Refused outright: no waiting for the timeout.
    std::fs::write(f.host.dir.join("refuse"), "").unwrap();
    f.send(&id, "four").unwrap();
    let four = f.queued_id(&id, 0);
    assert_eq!(f.m.unqueue(&id, &four).unwrap_err().code, "taken");
}

/// `life` and `uuid_of` of the fake above.
fn queue_lib() -> &'static str {
    QUEUE.split_once("q=\"\"").unwrap().0
}

#[test]
fn a_message_dropped_before_claude_read_it_can_be_sent_again() {
    // Claude was in a turn of its own, so the message had to wait.
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u queued; read -r l; life $u cancelled; stopped; read -r l; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.m.stop(&id).unwrap();
    assert_eq!(f.until(ChatState::Finished).meta.error, None);
    assert_eq!(f.queue(&id), [held("one")]);
    assert_eq!((f.sent(&id).len(), f.m.unfinished()), (0, 1));
    f.m.send_held(&id, &issue("K-1")).unwrap();
    assert_eq!((f.sent(&id), f.queue(&id)), (vec!["one".into()], vec![]));
}

#[test]
fn a_message_that_never_got_there_outlives_the_process() {
    let f = fx(&format!(
        r#"{}
read -r l; rec "$l"; uuid_of "$l" uuid; life $u started; ok
read -r l; uuid_of "$l" uuid; life $u queued; read -r l; life $u cancelled; stopped; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.until(ChatState::Finished);
    f.send(&id, "two").unwrap();
    f.m.stop(&id).unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(!f.m.is_running(&id));
    assert_eq!(f.queue(&id), [held("two")]);
    assert_eq!(f.sent(&id), ["one"]);
}

#[test]
fn a_failed_start_counts_as_unfinished() {
    let f = fx("");
    std::fs::remove_file(&f.host.bin).unwrap();
    let id = f.chat();
    f.send(&id, "one").unwrap();
    assert_eq!(
        f.until(ChatState::Failed).meta.error.unwrap().code,
        "not_found"
    );
    assert_eq!((f.m.busy(), f.m.unfinished()), (0, 1));
}

#[test]
fn deny_in_claudes_own_turn_takes_back_what_was_just_sent() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u queued; ask r1 Bash t1 '{{"command":"make x"}}'
read -r l; echo "$l" >> "$OUT/in"; life $u cancelled; read -r l; echo "$l" >> "$OUT/in"; stopped; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, "perm:t1", Answer::Deny).unwrap();
    assert_eq!(f.until(ChatState::Finished).meta.error, None);
    assert_eq!(f.queue(&id), [held("one")]);
    let sent = f.file("in");
    let (cancel, deny) = sent.split_once('\n').unwrap();
    assert!(cancel.contains("cancel_async_message") && deny.contains("deny"));
}

#[test]
fn an_unread_message_outlives_one_read_after_it() {
    // A slash command waits for the end of Claude's own turn; plain text
    // sent after it is read before.
    for (end, state, left, sent) in [
        (
            "ok; life $a started",
            ChatState::Working,
            vec![],
            vec!["two", "/compact"],
        ),
        (
            "read -r l; life $a cancelled; stopped",
            ChatState::Finished,
            vec![held("/compact")],
            vec!["two"],
        ),
    ] {
        let f = fx(&format!(
            r#"{}
read -r l; uuid_of "$l" uuid; a=$u; read -r l; uuid_of "$l" uuid; life $u started; {end}; read -r l"#,
            queue_lib()
        ));
        let id = f.chat();
        f.send(&id, "/compact").unwrap();
        f.send(&id, "two").unwrap();
        f.eventually("read", || f.sent(&id).contains(&"two".to_string()));
        if state == ChatState::Finished {
            f.m.stop(&id).unwrap();
        }
        f.until(ChatState::Finished);
        f.eventually("settled", || f.snap(&id).meta.state == state);
        f.eventually("settled", || f.queue(&id) == left);
        assert_eq!(f.sent(&id), sent);
    }
}

#[test]
fn an_answered_stop_does_not_hide_a_later_failure() {
    let f = fx(
        r#"read -r l; read -r l; i=${l#*request_id\":\"}; i=${i%%\"*}
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$i"
stopped; echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"m"}}}'; stopped; read -r l"#,
    );
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.m.stop(&id).unwrap();
    f.until(ChatState::Finished);
    f.until(ChatState::Failed);
}

#[test]
fn a_message_that_waited_for_claudes_own_turn_is_shown_as_working() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u queued; ok; life $u started; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "/context").unwrap();
    f.until(ChatState::Finished);
    f.until(ChatState::Working);
}

#[test]
fn a_late_stop_ends_the_turn_of_the_waiting_message() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid; w=$u; read -r l; uuid_of "$l" request_id
ok; life $w started
printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s","response":{{}}}}}}\n' "$u"
stopped; read -r l; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    f.m.stop(&id).unwrap();
    f.until(ChatState::Finished);
    f.until(ChatState::Working);
    let u = f.until(ChatState::Finished);
    assert_eq!(u.meta.error, None);
    assert_eq!(f.sent(&id), ["one", "two"]);
}

#[test]
fn a_message_read_during_a_turn_is_not_lost_with_the_process() {
    let f = fx(&format!(
        r#"{}
read -r l; rec "$l"; read -r l; uuid_of "$l" uuid; life $u started
rec '{{"type":"attachment","uuid":"x","attachment":{{"source_uuid":"'$u'"}}}}'; exit 3"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    f.until(ChatState::Failed);
    assert_eq!(f.queue(&id), []);
    f.m.dismiss_error(&id).unwrap();
    assert_eq!(f.snap(&id).meta.state, ChatState::NotRunning);
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn every_message_of_the_turn_that_was_not_written_down_comes_back() {
    // All three are read in one turn; only the second is recorded.
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started
read -r l; uuid_of "$l" uuid; life $u started; rec "$l"
read -r l; uuid_of "$l" uuid; life $u started; exit 3"#,
        queue_lib()
    ));
    let id = f.chat();
    for text in ["one", "two", "three"] {
        f.send(&id, text).unwrap();
    }
    let u = f.until(ChatState::Failed);
    assert_eq!(u.meta.error.unwrap().code, "died");
    assert_eq!(f.queue(&id), [held("one"), held("three")]);
    assert_eq!(f.sent(&id), ["two"]);
}

#[test]
fn a_message_taken_out_of_the_feed_leaves_a_number_out() {
    let f = fx("read -r l; exit 1");
    let id = f.chat();
    f.send(&id, "one").unwrap();
    let sent = f.until(ChatState::Working).seq;
    assert_eq!(f.until(ChatState::Failed).seq, sent + 2);
}

#[test]
fn a_command_claude_code_does_not_write_down_is_not_lost() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "/context").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(!f.m.is_running(&id));
    assert_eq!(f.queue(&id), []);
}

#[test]
fn a_message_read_while_the_process_ends_does_not_wait() {
    let body = format!(
        r#"{}
read -r l; rec "$l"; read -r l; uuid_of "$l" uuid; read -r l
trap 'rec "{{\"type\":\"attachment\",\"attachment\":{{\"source_uuid\":\"$u\"}}}}"; exit' TERM
echo x > "$OUT/ready"; while :; do sleep 0.05; done"#,
        queue_lib()
    );
    let f = fx_with(&body, Duration::from_millis(50));
    let id = f.chat();
    for text in ["one", "two", "three"] {
        f.send(&id, text).unwrap();
    }
    f.lines_of("ready", 1);
    f.m.stop(&id).unwrap();
    f.eventually("the process ends", || !f.m.is_running(&id));
    assert_eq!(f.queue(&id), [held("three")]);
}

#[test]
fn what_a_resting_process_writes_while_it_ends_counts() {
    let f = fx(&format!(
        r#"{}
trap 'sleep 0.3; rec "$l"; exit' TERM
read -r l; ok; read -r x"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(!f.m.is_running(&id));
    assert_eq!(f.queue(&id), []);
    assert_eq!(f.sent(&id), ["one"]);
}

const ASK_BASH: &str = r#"read -r l; rec "$l"
u=${l#*\"uuid\":\"}; echo '{"type":"command_lifecycle","state":"started","command_uuid":"'${u%%\"*}'"}'
ask r1 Bash t1 '{"command":"make x"}'; read -r a; printf '%s\n' "$a" > "$OUT/answer"
case "$a" in *'"allow"'*) ok;; *) stopped;; esac; read -r l"#;

#[test]
fn permission_then_allow() {
    let f = fx(ASK_BASH);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    let r = f.open_request(&id);
    assert_eq!(r, "perm:t1");
    f.m.answer(&id, &r, Answer::Allow).unwrap();
    f.until(ChatState::Finished);
    assert!(
        f.file("answer")
            .contains(r#""updatedInput":{"command":"make x"}"#)
    );
    // A second click finds nothing to answer.
    assert!(f.m.answer(&id, &r, Answer::Allow).is_err());
    assert!(
        f.snap(&id)
            .items
            .iter()
            .any(|i| matches!(i, Item::Request { answer: Some(a), .. } if a == "Allowed"))
    );
}

#[test]
fn allow_in_chat_sends_only_the_rules_for_this_chat() {
    let suggest = r#"read -r l; rec "$l"
ask r1 Bash t1 '{"command":"npm test"}' '[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test"}],"behavior":"allow","destination":"localSettings"},{"type":"setMode","mode":"acceptEdits","destination":"session"}]'
read -r a; printf '%s\n' "$a" > "$OUT/answer"; ok; read -r l"#;
    let f = fx(suggest);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    let rules = f.snap(&id).items.iter().find_map(|i| match i {
        Item::Request {
            request: Request::Permission { rules, .. },
            ..
        } => Some(rules.clone()),
        _ => None,
    });
    assert_eq!(rules, Some(vec!["Bash(npm test)".to_string()]));
    f.m.answer(&id, "perm:t1", Answer::AllowInChat).unwrap();
    f.until(ChatState::Finished);
    let sent: Value = serde_json::from_str(&f.file("answer")).unwrap();
    assert_eq!(
        sent.pointer("/response/response/updatedPermissions"),
        Some(
            &json!([{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test"}],
            "behavior":"allow","destination":"session"}])
        )
    );
    assert!(f.snap(&id).items.iter().any(
        |i| matches!(i, Item::Request { answer: Some(a), .. } if a == "Allowed in this chat")
    ));
}

#[test]
fn allow_in_chat_needs_suggested_rules() {
    let f = fx(ASK_BASH);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    assert!(f.m.answer(&id, "perm:t1", Answer::AllowInChat).is_err());
    f.m.answer(&id, "perm:t1", Answer::Allow).unwrap();
    f.until(ChatState::Finished);
}

#[test]
fn deny_ends_the_turn_without_an_error() {
    let f = fx(ASK_BASH);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, "perm:t1", Answer::Deny).unwrap();
    let u = f.until(ChatState::Finished);
    assert_eq!(u.meta.error, None);
    let a = f.file("answer");
    assert!(a.contains(r#""interrupt":true"#) && a.contains("doesn't want to proceed"));
}

#[test]
fn questions_go_to_updated_input() {
    let f = fx(r#"read -r l
ask r1 AskUserQuestion q1 '{"questions":[{"question":"Which?","options":[]}]}'
read -r a; printf '%s\n' "$a" > "$OUT/answer"; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    let answers = BTreeMap::from([("Which?".to_string(), "A, B".to_string())]);
    // The wrong kind of answer is refused and leaves the request open.
    assert!(f.m.answer(&id, "q1", Answer::Approve).is_err());
    f.m.answer(&id, "q1", Answer::Answers { answers }).unwrap();
    f.until(ChatState::Finished);
    let a: Value = serde_json::from_str(&f.file("answer")).unwrap();
    let input = &a["response"]["response"]["updatedInput"];
    assert_eq!(input["answers"]["Which?"], "A, B");
    assert_eq!(input["questions"][0]["question"], "Which?");
}

const PLAN: &str = r##"read -r l
case "$l" in *set_permission_mode*) read -r l;; esac
ask r1 ExitPlanMode p1 '{"plan":"# Do"}'; read -r a; printf '%s\n' "$a" > "$OUT/answer"; ok; read -r l"##;

#[test]
fn approve_restores_the_mode_before_plan() {
    for (before, want) in [(Some("acceptEdits"), "acceptEdits"), (None, "auto")] {
        let f = fx(PLAN);
        let id = f.chat();
        if let Some(m) = before {
            f.m.set_mode(&id, m).unwrap();
        }
        f.m.set_mode(&id, "plan").unwrap();
        f.send(&id, "go").unwrap();
        assert!(f.until(ChatState::NeedsYou).meta.mode == "plan");
        f.m.answer(&id, "p1", Answer::Approve).unwrap();
        assert_eq!(f.until(ChatState::Finished).meta.mode, want);
        assert!(f.file("args").contains("--permission-mode plan"));
        let a = f.file("answer");
        assert!(a.contains(r#""destination":"session""#), "{a}");
        assert!(a.contains(&format!(r#""mode":"{want}""#)), "{a}");
    }
}

#[test]
fn send_back_is_worded_as_the_user() {
    let f = fx(PLAN);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    let back = |c: &str| Answer::SendBack { comment: c.into() };
    assert!(f.m.answer(&id, "p1", back(" ")).is_err());
    f.m.answer(&id, "p1", back("use hello")).unwrap();
    f.until(ChatState::Finished);
    let a = f.file("answer");
    assert!(a.contains("the user said:\\nuse hello") && a.contains(r#""interrupt":false"#));
}

#[test]
fn mode_waits_for_the_turn_end() {
    let f = fx(r#"while read -r l; do echo "$l" >> "$OUT/in"
case "$l" in *'"type":"user"'*) while [ ! -f "$OUT/go" ]; do sleep 0.02; done; ok;; esac; done"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.m.set_mode(&id, "manual").unwrap();
    let meta = f.snap(&id).meta;
    assert_eq!(
        (meta.mode.as_str(), meta.pending_mode.as_deref()),
        ("auto", Some("manual"))
    );
    assert!(!f.file("in").contains("set_permission_mode"));
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    let u = f.until(ChatState::Finished);
    assert_eq!(
        (u.meta.mode.as_str(), u.meta.pending_mode),
        ("manual", None)
    );
    f.send(&id, "y").unwrap();
    f.until(ChatState::Finished);
    let sent = f.file("in");
    assert!(sent.contains(r#""mode":"manual""#), "{sent}");
    assert!(f.m.set_mode(&id, "bypassPermissions").is_err());
}

/// Runs `$model` with `$effort` and answers about both like Claude Code;
/// a model called `bad` is refused. `/model x` as a message switches too.
const MODELS: &str = r#"
model=m-default; effort=medium
while [ $# -gt 0 ]; do case "$1" in --model) model="m-$2";; --effort) effort="$2";; esac; shift; done
reply() { printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":%s}}\n' "$i" "$1"; }
while command read -r l; do echo "$l" >> "$OUT/in"
i=${l#*request_id\":\"}; i=${i%%\"*}
case "$l" in
*get_settings*) reply "{\"applied\":{\"model\":\"$model\",\"effort\":\"$effort\"}}";;
*get_context_usage*) reply '{"totalTokens":500,"rawMaxTokens":1000}';;
*apply_flag_settings*) effort=${l#*effortLevel\":\"}; effort=${effort%%\"*}; reply null;;
*set_model*) w=${l#*\"model\":\"}; w=${w%%\"*}
if [ "$w" = bad ]; then printf '{"type":"control_response","response":{"subtype":"error","request_id":"%s","error":"no such model"}}\n' "$i"
else model="m-$w"; reply "{\"model\":\"$model\"}"; fi;;
*'"type":"user"'*) case "$l" in *"/model x"*) model=m-x;; *wait*) while [ ! -f "$OUT/go" ]; do sleep 0.02; done;; esac
printf '{"type":"assistant","message":{"id":"a","model":"%s","content":[],"usage":{"input_tokens":40}}}\n' "$model"; ok;;
esac; done"#;

fn pick(model: &str, effort: &str) -> ModelChoice {
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    ModelChoice {
        model: some(model),
        effort: some(effort),
    }
}

impl Fx {
    /// Waits until the chat's details are as `want` says.
    fn meta_when(&self, id: &str, want: impl Fn(&ChatMeta) -> bool) -> ChatMeta {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let meta = self.snap(id).meta;
            if want(&meta) {
                return meta;
            }
            assert!(Instant::now() < end, "still {meta:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_chat_without_a_choice_runs_the_users_model() {
    let f = fx(MODELS);
    let id = f.chat();
    assert_eq!(f.snap(&id).meta.model, ModelChoice::default());
    f.send(&id, "x").unwrap();
    let meta = f.meta_when(&id, |m| {
        m.context.as_ref().is_some_and(|c| c.window.is_some())
    });
    assert_eq!(meta.model, pick("m-default", "medium"));
    assert_eq!(
        meta.context,
        Some(ContextUse {
            tokens: 500,
            window: Some(1000)
        })
    );
    let args = f.file("args");
    assert!(!args.contains("--model") && !args.contains("--effort"));
    f.m.shutdown(Duration::ZERO);
    assert_eq!(lock(&f.host.models)[&id].choice, ModelChoice::default());
}

#[test]
fn model_is_chosen_before_and_between_turns() {
    let f = fx(MODELS);
    let id = f.chat();
    f.m.set_model(&id, pick("a", "")).unwrap();
    f.m.set_model(&id, pick("", "low")).unwrap();
    assert_eq!(f.snap(&id).meta.model, pick("a", "low"));
    f.send(&id, "x").unwrap();
    f.meta_when(&id, |m| m.model == pick("m-a", "low"));
    assert!(f.file("args").contains("--model a --effort low"));
    f.until(ChatState::Finished);
    f.m.set_model(&id, pick("b", "")).unwrap();
    // The alias at once, the full id with the answer.
    f.meta_when(&id, |m| m.model == pick("m-b", "low"));
    f.m.set_model(&id, pick("", "max")).unwrap();
    f.meta_when(&id, |m| m.model == pick("m-b", "max"));
    assert_eq!(f.file("in").matches("set_model").count(), 1);
    assert_eq!(f.file("starts").lines().count(), 1);
    // The alias is kept: it means the newest model tomorrow too.
    assert_eq!(lock(&f.host.models)[&id].choice, pick("b", "max"));
    for bad in [pick("--x", ""), pick("a b", ""), pick("", "-1")] {
        assert!(f.m.set_model(&id, bad).is_err());
    }
}

#[test]
fn model_waits_for_the_turn_end() {
    let f = fx(MODELS);
    let id = f.chat();
    f.send(&id, "wait").unwrap();
    f.meta_when(&id, |m| m.model.model.is_some());
    f.m.set_model(&id, pick("b", "")).unwrap();
    f.m.set_model(&id, pick("", "low")).unwrap();
    let meta = f.snap(&id).meta;
    assert!(meta.model_pending);
    assert_eq!(meta.model, pick("b", "low"));
    assert_eq!(lock(&f.host.models)[&id].choice, pick("b", "low"));
    assert!(!f.file("in").contains("set_model"));
    // The turn goes on writing.
    let path = f.host.dir.join(format!("{id}.jsonl"));
    std::fs::write(&path, "{}\n".repeat(9)).unwrap();
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    let meta = f.meta_when(&id, |m| m.model == pick("m-b", "low"));
    assert!(!meta.model_pending);
    assert_eq!(lock(&f.host.models)[&id].since, 27);
}

#[test]
fn refused_model_goes_back() {
    let f = fx(MODELS);
    let id = f.chat();
    f.m.set_model(&id, pick("a", "low")).unwrap();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.m.set_model(&id, pick("bad", "")).unwrap();
    let meta = f.meta_when(&id, |m| m.error.is_some());
    assert_eq!(meta.error.unwrap().message, "no such model");
    assert_eq!(meta.model, pick("m-a", "low"));
    assert_eq!(lock(&f.host.models)[&id].choice, pick("a", "low"));
    f.m.set_model(&id, pick("b", "")).unwrap();
    assert_eq!(f.snap(&id).meta.error, None);
}

#[test]
fn a_model_typed_in_the_chat_is_kept() {
    let f = fx(MODELS);
    let id = f.chat();
    f.m.set_model(&id, pick("a", "low")).unwrap();
    f.send(&id, "/model x").unwrap();
    f.meta_when(&id, |m| m.model == pick("m-x", "low"));
    assert_eq!(lock(&f.host.models)[&id].choice, pick("m-x", "low"));
}

#[test]
fn a_model_used_elsewhere_is_taken_over() {
    let f = fx(MODELS);
    let known = Known {
        key: "K-1".into(),
        cwd: f.host.dir.clone(),
    };
    lock(&f.host.known).insert("old".into(), known);
    let reply = |model: &str, effort: &str| {
        json!({"type":"assistant","requestedModel":model,"effort":effort,"message":
            {"id":"m","model":model,"content":[],"usage":{"input_tokens":70}}})
        .to_string()
            + "\n"
    };
    let path = f.host.dir.join("old.jsonl");
    std::fs::write(&path, reply("r1", "high")).unwrap();
    let since = path.metadata().unwrap().len();
    lock(&f.host.models).insert(
        "old".into(),
        SavedModel {
            choice: pick("mine", "low"),
            window: Some(Window {
                model: "r1".into(),
                size: 200,
            }),
            since,
        },
    );
    // What was chosen here is newer than the record.
    let meta = f.snap("old").meta;
    assert_eq!(meta.model, pick("mine", "low"));
    assert_eq!(
        meta.context,
        Some(ContextUse {
            tokens: 70,
            window: Some(200)
        })
    );
    let both = reply("r1", "high") + &reply("r2", "max");
    std::fs::write(&path, both).unwrap();
    assert_eq!(f.snap("old").meta.model, pick("r2", "max"));
    f.send("old", "x").unwrap();
    f.until(ChatState::Finished);
    assert!(f.file("args").contains("--model r2 --effort max"));
}

#[test]
fn a_turn_tells_the_limits() {
    let f = fx(
        r#"read -r l; echo '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":9}}}}'
ok; read -r l"#,
    );
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    let limits = lock(&f.host.limits);
    assert_eq!(limits[0].five_hour.as_ref().unwrap().percent, 50);
}

#[test]
fn refused_mode_goes_back() {
    let f = fx(r#"while read -r l; do case "$l" in *'"type":"user"'*) ok;;
*set_permission_mode*) i=${l#*request_id\":\"}; i=${i%%\"*}
printf '{"type":"control_response","response":{"subtype":"error","request_id":"%s","error":"no auto"}}\n' "$i";; esac; done"#);
    let id = f.chat();
    f.m.set_mode(&id, "manual").unwrap();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.m.set_mode(&id, "auto").unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while f.snap(&id).meta.error.is_none() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    let meta = f.snap(&id).meta;
    assert_eq!(meta.mode, "manual");
    assert_eq!(meta.error.unwrap().message, "no auto");
}

#[test]
fn stop_interrupts_and_kills_after_the_timeout() {
    let polite = r#"while read -r l; do rec "$l"; case "$l" in *interrupt*) stopped;; esac; done"#;
    let deaf = r#"while read -r l; do rec "$l"; done"#;
    for (body, state, timeout) in [
        (polite, ChatState::Finished, 10_000),
        (deaf, ChatState::NotRunning, 300),
    ] {
        let f = fx_with(body, Duration::from_millis(timeout));
        let id = f.chat();
        f.send(&id, "x").unwrap();
        // Claude took the message.
        f.lines_of(&format!("{id}.jsonl"), 1);
        f.m.stop(&id).unwrap();
        assert_eq!(f.until(state).meta.error, None);
        f.m.stop(&id).unwrap();
    }
}

#[test]
fn death_closes_requests() {
    let f = fx("read -r l; ask r1 Bash t1 '{}'; sleep 0.3; echo 'out of memory' >&2; exit 1");
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::NeedsYou);
    let u = f.until(ChatState::Failed);
    let e = u.meta.error.unwrap();
    assert_eq!(
        (e.code.as_str(), e.message.as_str()),
        ("died", "out of memory")
    );
    let s = f.snap(&id);
    assert!(
        s.items
            .iter()
            .all(|i| !matches!(i, Item::Request { open: true, .. }))
    );
    assert_eq!(f.m.busy(), 0);
}

#[test]
fn cancelled_request_closes() {
    let f = fx(r#"read -r l; ask r1 Bash t1 '{}'
echo '{"type":"control_cancel_request","request_id":"r1"}'; sleep 0.2; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::NeedsYou);
    f.until(ChatState::Working);
    f.until(ChatState::Finished);
    let open = |i: &Item| matches!(i, Item::Request { open: true, .. });
    assert!(!f.snap(&id).items.iter().any(open));
}

#[test]
fn only_an_unrecorded_message_waits_to_be_sent_again() {
    // Dies before recording, then works.
    let f = fx(r#"read -r l; [ $(wc -l < "$OUT/starts") = 1 ] && exit 1
echo "$l" >> "$OUT/in"; rec "$l"; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "do it").unwrap();
    f.until(ChatState::Failed);
    assert_eq!(f.queue(&id), [held("do it")]);
    f.m.send_held(&id, &issue("K-1")).unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.queue(&id), []);
    assert_eq!(f.file("in").matches("do it").count(), 1);
    assert_eq!(f.snap(&id).items.len(), 1);

    // Dies after recording.
    let f = fx(r#"read -r l; rec "$l"; exit 1"#);
    let id = f.chat();
    f.send(&id, "do it").unwrap();
    f.until(ChatState::Failed);
    assert_eq!(f.queue(&id), []);
    f.m.dismiss_error(&id).unwrap();
    assert_eq!(f.until(ChatState::NotRunning).meta.error, None);
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn old_chat_keeps_its_folder_history_and_mode() {
    let f = fx(LOOP_OK);
    let cwd = f.host.dir.join("wt/K-1/api");
    std::fs::create_dir_all(&cwd).unwrap();
    let known = Known {
        key: "K-1".into(),
        cwd: cwd.clone(),
    };
    lock(&f.host.known).insert("old".into(), known);
    std::fs::write(
        f.host.dir.join("old.jsonl"),
        "{\"type\":\"user\",\"uuid\":\"u\",\"permissionMode\":\"default\",\"message\":{\"content\":\"before\"}}\n",
    )
    .unwrap();
    let s = f.snap("old");
    assert_eq!((s.items.len(), s.meta.mode.as_str()), (1, "manual"));
    assert!(s.writable);
    // Continued in a terminal meanwhile.
    std::fs::write(
        f.host.dir.join("old.jsonl"),
        "{\"type\":\"user\",\"uuid\":\"u\",\"permissionMode\":\"default\",\"message\":{\"content\":\"before\"}}\n{\"type\":\"user\",\"uuid\":\"v\",\"permissionMode\":\"plan\",\"message\":{\"content\":\"there\"}}\n",
    )
    .unwrap();
    let s = f.snap("old");
    assert_eq!((s.items.len(), s.meta.mode.as_str()), (2, "plan"));
    f.send("old", "now").unwrap();
    f.until(ChatState::Finished);
    assert!(f.file("args").contains("--resume old"));
    assert!(f.m.snapshot("nope", 10).is_err());
}

#[test]
fn chat_of_a_deleted_folder_is_read_only() {
    let f = fx(LOOP_OK);
    lock(&f.host.known).insert(
        "old".into(),
        Known {
            key: "K-1".into(),
            cwd: f.host.dir.join("wt/K-1/gone"),
        },
    );
    assert!(!f.snap("old").writable);
    assert_eq!(f.send("old", "x").unwrap_err().code, "folder");
    assert_eq!(f.snap("old").items.len(), 0);
}

#[test]
fn login_limit_and_other_errors() {
    let auth = r#"read -r l; echo '{"type":"result","subtype":"success","is_error":true,"api_error":"no_credential","result":"Not logged in"}'; read -r l"#;
    let limit = r#"read -r l; echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1797871200}}'
echo '{"type":"result","subtype":"success","is_error":true,"result":"Limit"}'; read -r l"#;
    let other = r#"read -r l; echo '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1}}'
echo '{"type":"result","subtype":"error_max_turns","is_error":true}'; read -r l"#;
    for (body, code, resets) in [
        (auth, "auth", None),
        (limit, "limit", Some(1797871200)),
        (other, "error", None),
    ] {
        let f = fx(body);
        let id = f.chat();
        f.send(&id, "x").unwrap();
        let e = f.until(ChatState::Failed).meta.error.unwrap();
        assert_eq!((e.code.as_str(), e.resets_at), (code, resets));
        assert!(!e.message.is_empty());
    }
}

#[test]
fn a_limit_is_told_with_its_kind() {
    for (kind, told) in [
        (
            r#","rateLimitType":"seven_day_opus""#,
            Some("seven_day_opus"),
        ),
        ("", None),
    ] {
        let f = fx(&format!(
            r#"read -r l; echo '{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","resetsAt":9{kind}}}}}'
echo '{{"type":"result","subtype":"success","is_error":true,"result":"limit"}}'; read -r l"#
        ));
        let id = f.agent(Access::Read);
        f.send(&id, "go").unwrap();
        assert_eq!(f.until_turns(2), ["start", "limit"]);
        let error = f.end(1).error.unwrap();
        assert_eq!((error.resets_at, error.limit.as_deref()), (Some(9), told));
    }
}

#[test]
fn missing_claude_fails_the_chat_and_keeps_the_message() {
    let f = fx(LOOP_OK);
    std::fs::remove_file(&f.host.bin).unwrap();
    let id = f.chat();
    f.send(&id, "x").unwrap();
    let u = f.until(ChatState::Failed);
    assert_eq!(u.meta.error.unwrap().code, "not_found");
    assert_eq!(f.queue(&id), [held("x")]);
    // Not the empty chat a new one would reuse, and it has a name.
    assert_ne!(f.chat(), id);
    let named = |c: &ChatSummary| c.id == id && c.title.as_deref() == Some("x");
    assert!(f.m.list("K-1", vec![]).iter().any(named));
    // Dismissed, the message stays.
    f.m.dismiss_error(&id).unwrap();
    assert_eq!(f.snap(&id).meta.error, None);
    assert_eq!(f.queue(&id), [held("x")]);
}

#[test]
fn two_chats_at_once_and_shutdown() {
    let f = fx("trap '' TERM; read -r l; rec \"$l\"; sleep 60");
    let a = f.chat();
    f.send(&a, "a").unwrap();
    let b = f.chat();
    assert_ne!(a, b);
    assert_eq!(f.chat(), b, "an empty chat is reused");
    f.m.send(&b, &issue("K-1"), "b").unwrap();
    assert_eq!(f.m.busy(), 2);
    assert_eq!(f.m.pids().len(), 2);
    let active = f.m.active();
    assert_eq!(active.len(), 2);
    assert_eq!(
        (active[0].issue.key.as_str(), active[0].state),
        ("K-1", ChatState::Working)
    );
    let pids = f.m.pids();
    let t = Instant::now();
    f.m.shutdown(Duration::from_millis(200));
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(f.m.busy(), 0);
    for pid in pids {
        assert!(gone(pid as i32), "{pid} outlived the app");
    }
}

#[test]
fn a_turn_claude_starts_itself_is_shown() {
    let f = fx(r#"read -r l; ok; sleep 0.2
echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"m9"}}}'
sleep 0.2; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.until(ChatState::Working);
    f.until(ChatState::Finished);
}

#[test]
fn list_merges_index_and_new_chats() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    let indexed = |id: &str| ChatSummary {
        id: id.into(),
        title: Some("T".into()),
        last_activity: Some("2026-01-01T00:00:00Z".into()),
        user_messages: 3,
        state: ChatState::NotRunning,
    };
    let l = f.m.list("K-1", vec![indexed("old")]);
    assert_eq!(
        l.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        [&id, "old"]
    );
    assert_eq!(l[0].title, None);
    f.send(&id, "Hello there").unwrap();
    f.until(ChatState::Finished);
    let l = f.m.list("K-1", vec![indexed("old")]);
    assert_eq!(l[0].title.as_deref(), Some("Hello there"));
    let l = f.m.list("K-1", vec![indexed("old"), indexed(&id)]);
    assert_eq!(l.len(), 2);
    assert_eq!(
        l.iter().find(|c| c.id == id).unwrap().state,
        ChatState::Finished
    );
    assert!(f.m.list("K-2", vec![]).is_empty());
}

#[test]
fn delete_hides_the_chat_and_ends_its_process() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    assert!(f.m.is_running(&id));
    // As the index would know it once Claude Code wrote the transcript.
    let known = Known {
        key: "K-1".into(),
        cwd: f.host.dir.join("wt/K-1"),
    };
    lock(&f.host.known).insert(id.clone(), known);
    let held = f.m.get(&id).unwrap();
    let pid = f.m.pids()[0] as i32;
    f.m.delete(&id).unwrap();
    assert!(lock(&held).process.is_none());
    // Waited for: no such process any more.
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    assert!(f.m.pids().is_empty() && !f.m.is_running(&id));
    assert!(f.m.list("K-1", vec![]).is_empty());
    assert_eq!(f.m.snapshot(&id, 10).unwrap_err().code, "gone");
    // Someone who got it before the delete may not start it again.
    lock(&f.m.chats).insert(id.clone(), held);
    assert_eq!(f.send(&id, "y").unwrap_err().code, "gone");
    assert_eq!(f.m.dismiss_error(&id).unwrap_err().code, "gone");
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn a_delete_not_saved_leaves_the_chat_as_it_was() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.host
        .stuck
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(f.m.delete(&id).unwrap_err().message, "disk full");
    assert!(f.m.is_running(&id));
    f.send(&id, "y").unwrap();
    f.until(ChatState::Finished);
}

#[test]
fn delete_waits_for_claude() {
    let f = fx(r#"while read -r l; do rec "$l"; done"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    assert_eq!(f.m.delete(&id).unwrap_err().code, "busy");
    assert_eq!(f.snap(&id).meta.state, ChatState::Working);
}

#[test]
fn delete_hides_a_chat_nothing_opened() {
    let f = fx(LOOP_OK);
    let known = Known {
        key: "K-1".into(),
        cwd: f.host.dir.join("wt/K-1"),
    };
    lock(&f.host.known).insert("old".into(), known);
    f.m.delete("old").unwrap();
    assert_eq!(f.m.snapshot("old", 10).unwrap_err().code, "gone");
}

fn append(f: &Fx, id: &str, line: &str) {
    use std::io::Write;
    let path = f.host.dir.join(format!("{id}.jsonl"));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

fn mode_line(mode: &str) -> String {
    format!(r#"{{"type":"permission-mode","permissionMode":"{mode}"}}"#)
}

#[test]
fn mode_changed_in_a_terminal_wins_over_an_older_choice() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.m.set_mode(&id, "acceptEdits").unwrap();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert_eq!(f.snap(&id).meta.mode, "acceptEdits");
    append(&f, &id, &mode_line("default"));
    assert_eq!(f.snap(&id).meta.mode, "manual");
    // Picked here since, and not in the transcript yet.
    f.m.set_mode(&id, "plan").unwrap();
    append(
        &f,
        &id,
        r#"{"type":"user","uuid":"z","message":{"content":"y"}}"#,
    );
    assert_eq!(f.snap(&id).meta.mode, "plan");
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    assert!(
        f.file("args")
            .lines()
            .last()
            .unwrap()
            .contains("--permission-mode plan")
    );
}

#[test]
fn approve_after_a_restart_returns_to_the_recorded_mode() {
    let f = fx(PLAN);
    lock(&f.host.known).insert(
        "old".into(),
        Known {
            key: "K-1".into(),
            cwd: f.host.dir.join("wt/K-1"),
        },
    );
    append(&f, "old", &mode_line("default"));
    append(&f, "old", &mode_line("plan"));
    assert_eq!(f.snap("old").meta.mode, "plan");
    f.send("old", "go").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer("old", "p1", Answer::Approve).unwrap();
    f.until(ChatState::Finished);
    assert!(f.file("answer").contains(r#""mode":"manual""#));
}

#[test]
fn a_failed_chat_follows_its_transcript_too() {
    let f = fx(r#"read -r l; rec "$l"; exit 1"#);
    let id = f.chat();
    f.send(&id, "do it").unwrap();
    f.until(ChatState::Failed);
    append(
        &f,
        &id,
        r#"{"type":"user","uuid":"z","message":{"content":"in a terminal"}}"#,
    );
    assert_eq!(f.snap(&id).items.len(), 2);

    // A message that never got there must not vanish.
    let f = fx("read -r l; exit 1");
    let id = f.chat();
    f.send(&id, "do it").unwrap();
    f.until(ChatState::Failed);
    append(&f, &id, &mode_line("auto"));
    assert_eq!(f.queue(&id), [held("do it")]);
}

#[test]
fn a_request_outside_a_turn_is_shown_and_answered() {
    // One comes before the result and stays, one comes after it.
    let f = fx(r#"read -r l; ask r1 Bash t1 '{"command":"a"}'; ok
ask r2 Bash t2 '{"command":"b"}'
read -r a; printf '%s\n' "$a" >> "$OUT/answer"; read -r a; printf '%s\n' "$a" >> "$OUT/answer"; read -r l"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let open = |f: &Fx| {
        let is = |i: &&Item| matches!(i, Item::Request { open: true, .. });
        f.snap(&id).items.iter().filter(is).count()
    };
    while open(&f) < 2 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(f.snap(&id).meta.state, ChatState::NeedsYou);
    assert_eq!((f.m.busy(), f.m.active().len()), (1, 1));
    f.m.answer(&id, "perm:t1", Answer::Allow).unwrap();
    f.m.answer(&id, "perm:t2", Answer::Allow).unwrap();
    assert_eq!(f.snap(&id).meta.state, ChatState::Finished);
    while f.file("answer").lines().count() < 2 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn commands_in_their_own_group_end_with_the_chat() {
    // `set -m` gives a background job its own group, like Claude Code does.
    let f = fx(r#"read -r l; rec "$l"; set -m; sleep 60 & echo $! > "$OUT/child"; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    let child: i32 = f.file("child").trim().parse().unwrap();
    f.m.delete(&id).unwrap();
    assert!(gone(child));
}

#[test]
fn a_denial_outside_a_turn_does_not_hide_the_next_failure() {
    let f = fx(
        r#"read -r l; ok; ask r1 Bash t1 '{"command":"a"}'; read -r a
printf '%s\n' '{"type":"stream_event","event":{"type":"message_start"}}'; sleep 0.3; exit 1"#,
    );
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, "perm:t1", Answer::Deny).unwrap();
    f.until(ChatState::Failed);
}

/// The same chats, as after a restart of jirmux.
fn restart(f: &Fx, id: &str) -> Arc<Manager> {
    let cwd = f.host.task_dir("K-1");
    lock(&f.host.known).insert(
        id.into(),
        Known {
            key: "K-1".into(),
            cwd,
        },
    );
    // It counts the turns anew.
    lock(&f.host.turns).clear();
    Arc::new(Manager::new(f.host.clone()))
}

const MODE_AUTO: &str = r#"{"type":"user","permissionMode":"auto","message":{"content":"x"}}"#;

#[test]
fn a_failed_turn_keeps_the_mode_chosen_during_it() {
    let f = fx(&format!(
        r#"read -r l; sleep 0.3; rec "$l"; rec '{MODE_AUTO}'; echo '{{"type":"result","subtype":"success","is_error":true,"result":"boom"}}'; read -r l"#
    ));
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.m.set_mode(&id, "manual").unwrap();
    assert_eq!(f.until(ChatState::Failed).meta.mode, "manual");
    f.m.dismiss_error(&id).unwrap();
    assert_eq!(f.until(ChatState::NotRunning).meta.mode, "manual");
    assert_eq!(f.snap(&id).meta.mode, "manual");
}

#[test]
fn a_chosen_mode_survives_a_restart() {
    let f = fx(&format!(
        r#"while read -r l; do rec "$l"; case "$l" in *'"type":"user"'*) rec '{MODE_AUTO}'; ok;; esac; done"#
    ));
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.until(ChatState::Finished);
    f.m.set_mode(&id, "manual").unwrap();
    f.m.shutdown(Duration::from_millis(10));
    let m = restart(&f, &id);
    assert_eq!(m.snapshot(&id, 10).unwrap().meta.mode, "manual");
    // What a terminal records later still wins.
    append(&f, &id, &mode_line("acceptEdits"));
    assert_eq!(m.snapshot(&id, 10).unwrap().meta.mode, "acceptEdits");
}

#[test]
fn an_approved_plan_survives_a_restart() {
    let f = fx(PLAN);
    let id = f.chat();
    f.m.set_mode(&id, "manual").unwrap();
    f.m.set_mode(&id, "plan").unwrap();
    f.send(&id, "go").unwrap();
    append(&f, &id, &mode_line("plan"));
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, "p1", Answer::Approve).unwrap();
    f.until(ChatState::Finished);
    f.m.shutdown(Duration::from_millis(10));
    assert_eq!(
        restart(&f, &id).snapshot(&id, 10).unwrap().meta.mode,
        "manual"
    );
}

#[test]
fn a_new_message_goes_before_the_lost_one() {
    let f = fx(r#"read -r l; case "$l" in *lost*) exit 1;; esac; rec "$l"; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "lost").unwrap();
    f.until(ChatState::Failed);
    f.send(&id, "go on").unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.sent(&id), ["go on"]);
    assert_eq!(f.queue(&id), [held("lost")]);
}

#[test]
fn a_lost_message_stays_after_a_stop() {
    let f = fx_with(
        "trap '' TERM INT; read -r l; sleep 30",
        Duration::from_millis(100),
    );
    let id = f.chat();
    append(&f, &id, &mode_line("auto"));
    f.send(&id, "do it").unwrap();
    f.until(ChatState::Working);
    f.lines_of("starts", 1);
    f.m.stop(&id).unwrap();
    assert_eq!(f.until(ChatState::NotRunning).meta.error, None);
    append(&f, &id, &mode_line("auto"));
    assert_eq!(f.queue(&id), [held("do it")]);
    f.m.send_held(&id, &issue("K-1")).unwrap();
    f.lines_of("starts", 2);
}

#[test]
fn a_mode_picked_before_the_message_is_recorded_survives_a_quit() {
    let f = fx(&format!(
        r#"read -r l; sleep 0.3; rec "$l"; rec '{MODE_AUTO}'; ok; read -r l"#
    ));
    let id = f.chat();
    f.send(&id, "x").unwrap();
    f.m.set_mode(&id, "manual").unwrap();
    assert_eq!(f.until(ChatState::Finished).meta.mode, "manual");
    f.m.shutdown(Duration::from_millis(10));
    assert_eq!(
        restart(&f, &id).snapshot(&id, 10).unwrap().meta.mode,
        "manual"
    );
}

#[test]
fn plan_picked_during_a_turn_keeps_the_mode_before_it() {
    let f = fx(&format!(
        r#"read -r l; rec "$l"; rec '{MODE_AUTO}'; sleep 0.3; ok; while read -r l; do :; done"#
    ));
    let id = f.chat();
    f.m.set_mode(&id, "manual").unwrap();
    f.send(&id, "x").unwrap();
    f.m.set_mode(&id, "plan").unwrap();
    f.until(ChatState::Finished);
    f.m.shutdown(Duration::from_millis(10));
    let saved = lock(&f.host.modes).get(&id).cloned().unwrap();
    assert_eq!(
        (saved.mode.as_str(), saved.before_plan.as_str()),
        ("plan", "manual")
    );
}

#[test]
fn a_mode_older_than_a_choice_does_not_come_back_through_plan() {
    let f = fx(PLAN);
    let cwd = f.host.task_dir("K-1");
    lock(&f.host.known).insert(
        "old".into(),
        Known {
            key: "K-1".into(),
            cwd,
        },
    );
    append(&f, "old", &mode_line("auto"));
    f.snap("old");
    f.m.set_mode("old", "manual").unwrap();
    f.m.set_mode("old", "plan").unwrap();
    f.m.shutdown(Duration::from_millis(10));
    // Sent with Plan, in a terminal or before a crash.
    append(&f, "old", &mode_line("plan"));
    let m = restart(&f, "old");
    assert_eq!(m.snapshot("old", 10).unwrap().meta.mode, "plan");
    m.send("old", &issue("K-1"), "go").unwrap();
    f.until(ChatState::NeedsYou);
    m.answer("old", "p1", Answer::Approve).unwrap();
    f.until(ChatState::Finished);
    assert!(
        f.file("answer").contains(r#""mode":"manual""#),
        "{}",
        f.file("answer")
    );
}

#[test]
fn a_terminal_is_followed_after_a_lost_message() {
    let f = fx("read -r l; exit 1");
    let id = f.chat();
    append(&f, &id, &mode_line("auto"));
    f.send(&id, "lost").unwrap();
    f.until(ChatState::Failed);
    append(
        &f,
        &id,
        r#"{"type":"user","uuid":"z","permissionMode":"default","message":{"content":"in a terminal"}}"#,
    );
    let s = f.snap(&id);
    assert_eq!(s.meta.mode, "manual");
    assert!(s.items.iter().any(|i| i.id() == "z"));
}

#[test]
fn commands_that_start_another_session_are_refused() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    for text in ["/clear", "/reset now", " /new"] {
        assert_eq!(f.send(&id, text).unwrap_err().code, "new_chat", "{text}");
    }
    assert!(f.snap(&id).items.is_empty());
    f.send(&id, "/clearly not").unwrap();
}

/// What the user was told: states and what is asked.
fn told(f: &Fx) -> Vec<(ChatState, Option<Ask>)> {
    lock(&f.host.told)
        .iter()
        .map(|c| (c.state, c.asks))
        .collect()
}

fn active(f: &Fx) -> Vec<(String, ChatState)> {
    let active = f.m.active().into_iter();
    active.map(|c| (c.id, c.state)).collect()
}

const ASKS: &str = r#"read -r l; rec "$l"; ask r1 Bash t1 '{"command":"ls"}'; read -r l; ask r2 AskUserQuestion t2 '{"questions":[]}'; read -r l; ask r3 ExitPlanMode t3 '{"plan":"p"}'; read -r l; ok; read -r l"#;

#[test]
fn tells_once_what_claude_waits_for() {
    let f = fx(ASKS);
    let id = f.chat();
    f.send(&id, "Name me").unwrap();
    let mut want = Vec::new();
    for ask in [Ask::Permission, Ask::Question, Ask::Plan] {
        let u = f.until(ChatState::NeedsYou);
        assert_eq!(u.meta.asks, Some(ask));
        want.push((ChatState::NeedsYou, Some(ask)));
        assert_eq!(told(&f), want);
        let answer = match ask {
            Ask::Permission => Answer::Allow,
            Ask::Question => Answer::Answers {
                answers: BTreeMap::new(),
            },
            Ask::Plan => Answer::Approve,
        };
        f.m.answer(&id, &f.open_request(&id), answer).unwrap();
    }
    let u = f.until(ChatState::Finished);
    assert!(u.meta.unseen && u.meta.asks.is_none());
    want.push((ChatState::Finished, None));
    assert_eq!(told(&f), want);
    assert_eq!(lock(&f.host.told)[0].title.as_deref(), Some("Name me"));
}

#[test]
fn tells_every_request_of_several_open_at_once() {
    let f = fx(
        r#"read -r l; rec "$l"; ask r1 Bash t1 '{"command":"ls"}'; until [ -f "$OUT/go" ]; do sleep 0.02; done
ask r2 AskUserQuestion t2 '{"questions":[]}'; read -r l"#,
    );
    for watched in [false, true] {
        let _ = std::fs::remove_file(f.host.dir.join("go"));
        lock(&f.host.told).clear();
        let id = f.chat();
        f.m.watch(watched.then_some(&*id));
        assert_eq!(f.m.is_watched(&id), watched);
        f.send(&id, "a").unwrap();
        f.eventually("asked", || f.snap(&id).meta.state == ChatState::NeedsYou);
        f.m.watch(None);
        std::fs::write(f.host.dir.join("go"), "").unwrap();
        let question = (ChatState::NeedsYou, Some(Ask::Question));
        f.eventually("second", || told(&f).contains(&question));
        // The first one came while the chat was on screen.
        let mut want = vec![(ChatState::NeedsYou, Some(Ask::Permission)), question];
        want.drain(..usize::from(watched));
        assert_eq!(told(&f), want);
    }
}

#[test]
fn a_turn_that_ends_with_a_request_open_is_told_once_it_closes() {
    for (end, how) in [("ok", ChatState::Finished), ("stopped", ChatState::Failed)] {
        let f = fx(&format!(
            r#"read -r l; rec "$l"; ask r1 Bash t1 '{{}}'; {end}
echo '{{"type":"control_cancel_request","request_id":"r1"}}'; read -r l"#
        ));
        let id = f.chat();
        f.send(&id, "a").unwrap();
        f.until(ChatState::NeedsYou);
        assert!(f.until(how).meta.unseen);
        assert_eq!(active(&f), [(id, how)]);
        let asked = (ChatState::NeedsYou, Some(Ask::Permission));
        assert_eq!(told(&f), [asked, (how, None)]);
    }
}

#[test]
fn the_end_of_claudes_own_turn_before_a_waiting_message_is_no_news() {
    let f = fx(&format!(
        r#"{}
read -r l; rec "$l"; uuid_of "$l" uuid; life $u queued; ok; life $u started; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "/context").unwrap();
    assert!(!f.until(ChatState::Finished).meta.unseen);
    f.until(ChatState::Working);
    assert!(f.until(ChatState::Finished).meta.unseen);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);
}

#[test]
fn a_turn_whose_waiting_message_never_starts_is_news() {
    for (end, how) in [("ok", ChatState::Finished), ("stopped", ChatState::Failed)] {
        let f = fx(&format!(r#"read -r l; rec "$l"; read -r l; {end}; exit 1"#));
        let id = f.chat();
        f.send(&id, "one").unwrap();
        f.send(&id, "two").unwrap();
        f.eventually("news", || active(&f) == [(id.clone(), how)]);
        assert_eq!(told(&f), [(how, None)]);
        assert_eq!(f.queue(&id), [held("two")]);
    }
}

#[test]
fn a_waiting_message_does_not_hide_a_dead_process() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u queued; exit 1"#,
        queue_lib()
    ));
    f.send(&f.chat(), "a").unwrap();
    assert!(f.until(ChatState::Failed).meta.unseen);
    assert_eq!(told(&f), [(ChatState::Failed, None)]);
}

#[test]
fn a_finished_chat_is_active_until_it_is_looked_at() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.until(ChatState::Finished);
    assert_eq!(active(&f), [(id.clone(), ChatState::Finished)]);
    f.m.watch(Some(&id));
    assert!(!f.until(ChatState::Finished).meta.unseen);
    assert_eq!(active(&f), []);
    // Still on screen.
    f.send(&id, "b").unwrap();
    assert!(!f.until(ChatState::Finished).meta.unseen);
    assert_eq!(told(&f).len(), 1);
    f.m.watch(None);
    f.send(&id, "c").unwrap();
    assert!(f.until(ChatState::Finished).meta.unseen);
    assert_eq!(told(&f).len(), 2);
}

#[test]
fn a_stop_by_the_user_is_no_news() {
    let f = fx(r#"read -r l; rec "$l"; echo x > "$OUT/on"; read -r l; stopped; read -r l"#);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.lines_of("on", 1);
    f.m.stop(&id).unwrap();
    assert!(!f.until(ChatState::Finished).meta.unseen);
    assert_eq!((told(&f), active(&f)), (vec![], vec![]));
}

#[test]
fn a_finished_chat_whose_process_ends_is_still_news() {
    let f = fx(r#"read -r l; rec "$l"; ok"#);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    assert!(f.until(ChatState::NotRunning).meta.unseen);
    assert_eq!(active(&f), [(id, ChatState::Finished)]);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);
}

#[test]
fn a_dead_process_is_news() {
    let f = fx(r#"read -r l; rec "$l"; exit 1"#);
    f.send(&f.chat(), "a").unwrap();
    assert!(f.until(ChatState::Failed).meta.unseen);
    assert_eq!(told(&f), [(ChatState::Failed, None)]);
}

#[test]
fn a_turn_a_waiting_message_follows_is_no_news() {
    let f = fx(QUEUE);
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.send(&id, "end").unwrap();
    assert!(!f.until(ChatState::Finished).meta.unseen);
    f.until(ChatState::Working);
    assert!(f.until(ChatState::Finished).meta.unseen);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);
}

#[test]
fn active_chats_start_with_the_most_urgent() {
    let f = fx(
        r#"read -r l; rec "$l"; case "$l" in *ask*) ask r1 Bash t1 '{}';; *end*) ok;; *die*) exit 1;; esac; read -r l"#,
    );
    for (text, state) in [
        ("end", ChatState::Finished),
        ("work", ChatState::Working),
        ("ask", ChatState::NeedsYou),
        ("die", ChatState::Failed),
    ] {
        let id = f.chat();
        f.send(&id, text).unwrap();
        f.eventually(text, || f.snap(&id).meta.state == state);
    }
    let states: Vec<_> = active(&f).into_iter().map(|c| c.1).collect();
    use ChatState::*;
    assert_eq!(states, [NeedsYou, Failed, Finished, Working]);
}

/// The process of a chat at rest has ended, and the chat goes on in a new one.
fn stopped_and_goes_on(f: &Fx, id: &str) {
    f.stop_idle(id);
    assert!(!f.m.is_running(id));
    f.send(id, "again").unwrap();
    f.lines_of("starts", 2);
    assert!(f.file("args").contains(&format!("--resume {id}")));
}

#[test]
fn a_chat_at_rest_gives_its_process_back() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.m.set_mode(&id, "manual").unwrap();
    f.send(&id, "a").unwrap();
    f.until(ChatState::Finished);
    f.m.stop_idle(Duration::from_secs(60));
    assert!(f.m.is_running(&id), "too early");
    f.m.watch(Some(&id));
    f.stop_idle(&id);
    assert!(f.m.is_running(&id), "on screen");
    f.m.watch(None);
    f.stop_idle(&id);
    let meta = f.snap(&id).meta;
    assert_eq!((meta.state, meta.error), (ChatState::NotRunning, None));
    assert_eq!(
        (meta.mode.as_str(), f.sent(&id)),
        ("manual", vec!["a".into()])
    );
    stopped_and_goes_on(&f, &id);
    f.until(ChatState::Finished);
    assert_eq!(f.sent(&id), ["a", "again"]);
}

#[test]
fn an_unseen_end_outlives_the_process() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(!f.m.is_running(&id));
    assert_eq!(active(&f), [(id, ChatState::Finished)]);
    assert_eq!(told(&f).len(), 1);
}

#[test]
fn a_chat_with_something_going_on_keeps_its_process() {
    let tasks = |t: &str| {
        format!(r#"echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[{t}]}}'"#)
    };
    let some = tasks(r#"{"task_id":"b"}"#);
    let cron = r#"echo '{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"CronCreate","input":{}}]}}'"#;
    for (what, before, kept) in [
        ("a task", some.clone(), true),
        ("a task that ended", format!("{some}; {}", tasks("")), false),
        ("a schedule", cron.into(), true),
        ("a command", "set -m; sleep 60 &".into(), true),
    ] {
        let f = fx(&format!(
            r#"read -r l; rec "$l"; {before}
ok; read -r l"#
        ));
        let id = f.chat();
        f.send(&id, "a").unwrap();
        f.until(ChatState::Finished);
        f.stop_idle(&id);
        assert_eq!(f.m.is_running(&id), kept, "{what}");
    }
    // Working, or waiting for the user after the turn has ended.
    for (body, state) in [
        ("read -r l; read -r l", ChatState::Working),
        (
            "read -r l; ok; ask r1 Bash t1 '{}'; read -r l",
            ChatState::NeedsYou,
        ),
    ] {
        let f = fx(body);
        let id = f.chat();
        f.send(&id, "a").unwrap();
        f.until(state);
        f.stop_idle(&id);
        assert!(f.m.is_running(&id));
    }
}

#[test]
fn rules_allowed_in_the_chat_outlive_its_process() {
    let f = fx(r#"read -r l; rec "$l"
ask r1 Bash t1 '{}' '[{"type":"addRules","rules":[{"toolName":"Bash"}],"behavior":"allow"}]'
read -r a; ok; read -r l"#);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, "perm:t1", Answer::AllowInChat).unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(!f.m.is_running(&id));
    assert_eq!(f.host.saved_rules(&id), ["Bash"]);
    assert!(!f.file("args").contains("permissions"));
    f.send(&id, "b").unwrap();
    f.until(ChatState::NeedsYou);
    assert!(
        f.file("args")
            .contains(r#"{"permissions":{"allow":["Bash"]}}"#)
    );
    // Allowed again, it is kept once.
    f.m.answer(&id, "perm:t1", Answer::AllowInChat).unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.host.saved_rules(&id), ["Bash"]);
}

#[test]
fn rules_allowed_in_the_chat_are_known_after_a_restart() {
    let f = fx(r#"read -r l; rec "$l"; ok; read -r l"#);
    let known = Known {
        key: "K-1".into(),
        cwd: f.host.dir.clone(),
    };
    lock(&f.host.known).insert("old".into(), known);
    f.host.save_rules("old", &["Bash(npm test)".into()]);
    f.send("old", "a").unwrap();
    f.until(ChatState::Finished);
    assert!(f.file("args").contains(r#""allow":["Bash(npm test)"]"#));
}

#[test]
fn denying_an_agent_leaves_the_turn_and_its_messages_alone() {
    // Claude Code goes on with the turn: only the agent is stopped.
    let f = fx(&format!(
        r#"{}
read -r l; rec "$l"; uuid_of "$l" uuid; life $u started
echo '{{"type":"control_request","request_id":"r1","request":{{"subtype":"can_use_tool","agent_id":"a1","tool_name":"Bash","tool_use_id":"t1","input":{{}}}}}}'
read -r w; read -r a; printf '%s\n' "$a" > "$OUT/answer"
until [ -f "$OUT/go" ]; do sleep 0.02; done; rec "$w"; uuid_of "$w" uuid; life $u started; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.until(ChatState::NeedsYou);
    f.send(&id, "two").unwrap();
    f.m.answer(&id, "perm:t1", Answer::Deny).unwrap();
    f.lines_of("answer", 1);
    assert!(f.file("answer").contains(r#""behavior":"deny""#));
    assert_eq!(f.queue(&id), [waiting("two")]);
    assert_eq!(f.snap(&id).meta.state, ChatState::Working);
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert!(f.until(ChatState::Finished).meta.unseen);
    assert_eq!(told(&f).last(), Some(&(ChatState::Finished, None)));
}

#[test]
fn dismissing_an_error_leaves_the_process_alone() {
    let f = fx(r#"while read -r l; do rec "$l"
case "$l" in *bad*) echo '{"type":"result","subtype":"success","is_error":true,"result":"Limit"}';; *) ok;; esac; done"#);
    let id = f.chat();
    f.send(&id, "bad").unwrap();
    f.until(ChatState::Failed);
    f.m.dismiss_error(&id).unwrap();
    let meta = f.snap(&id).meta;
    assert_eq!(
        (meta.state, meta.error, meta.unseen),
        (ChatState::Finished, None, false)
    );
    f.send(&id, "go on").unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn a_chat_that_was_not_logged_in_goes_on_in_a_new_process() {
    let f = fx(r#"[ $(wc -l < "$OUT/starts") = 1 ] || ok2=1
while read -r l; do rec "$l"
[ "$ok2" ] && ok || echo '{"type":"result","subtype":"success","is_error":true,"api_error":"no_credential"}'; done"#);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.until(ChatState::Failed);
    f.m.dismiss_error(&id).unwrap();
    f.send(&id, "b").unwrap();
    f.until(ChatState::Working);
    f.until(ChatState::Finished);
    assert_eq!(f.file("starts").lines().count(), 2);
    assert_eq!(f.sent(&id), ["a", "b"]);
}

#[test]
fn a_message_outlives_a_chat_that_cannot_be_resumed() {
    // An error comes before anything is read.
    let f = fx("stopped; read -r l; exit 1");
    let id = f.chat();
    append(&f, &id, &mode_line("auto"));
    f.send(&id, "do it").unwrap();
    f.eventually("back", || f.queue(&id) == [held("do it")]);
    assert_eq!((f.sent(&id).len(), f.m.unfinished()), (0, 1));
}

#[test]
fn a_new_message_does_not_replace_one_that_was_not_read() {
    // The process still lives after the error.
    let f = fx("stopped; until [ -f \"$OUT/go\" ]; do sleep 0.02; done; exit 1");
    let id = f.chat();
    f.send(&id, "one").unwrap();
    f.until(ChatState::Failed);
    assert_eq!(f.m.unfinished(), 1);
    f.send(&id, "two").unwrap();
    assert_eq!(f.queue(&id), [held("one")]);
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    f.eventually("back", || f.queue(&id).len() == 2);
    assert_eq!(f.queue(&id), [held("two"), held("one")]);
}

#[test]
fn the_end_of_a_background_task_counts_as_activity() {
    let f = fx(r#"read -r l; rec "$l"
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b"}]}'; ok
until [ -f "$OUT/go" ]; do sleep 0.02; done
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'; echo x > "$OUT/told"; read -r l"#);
    let id = f.chat();
    f.send(&id, "a").unwrap();
    f.until(ChatState::Finished);
    let chat = f.m.get(&id).unwrap();
    let before = lock(&chat).active;
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    f.eventually("ended", || !lock(&chat).background);
    assert!(lock(&chat).active > before);
}

#[test]
fn a_schedule_comes_back_with_a_resumed_chat() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    append(
        &f,
        &id,
        r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t","name":"CronCreate","input":{}}]}}"#,
    );
    f.send(&id, "a").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    assert!(f.m.is_running(&id));
}

fn agent_chat(access: Access) -> AgentChat {
    AgentChat {
        key: "K-1".into(),
        title: "Architect".into(),
        access,
        note: "Propose.".into(),
        commands: Vec::new(),
        all_repos: false,
        mcp: Vec::new(),
    }
}

impl Fx {
    fn agent(&self, access: Access) -> String {
        self.m
            .create_agent(agent_chat(access), ModelChoice::default())
            .unwrap()
    }
    /// What the host was told of turns, one word or line for each.
    fn turns(&self) -> Vec<String> {
        let turns = lock(&self.host.turns);
        let line = |end: &Option<TurnEnd>| match end {
            None => "start".into(),
            Some(e) if e.stopped => {
                assert_eq!(e.error, None);
                "stopped".into()
            }
            Some(e) => match &e.error {
                Some(error) => error.code.clone(),
                None if e.background => format!("on {}", e.text()),
                None => format!("ok {} {}", e.text(), e.tokens),
            },
        };
        turns.iter().map(|(_, end)| line(end)).collect()
    }
    /// The end the host was told at `at`.
    fn end(&self, at: usize) -> TurnEnd {
        lock(&self.host.turns)[at].1.clone().unwrap()
    }
    fn until_turns(&self, n: usize) -> Vec<String> {
        self.eventually("turns", || self.turns().len() >= n);
        self.turns()
    }
    fn set_unreadable(&self, on: bool) {
        let flag = &self.host.unreadable;
        flag.store(on, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Every message is answered with `done` and 7 tokens.
const DONE: &str = r#"done_() { echo '{"type":"result","subtype":"success","is_error":false,"result":"done","usage":{"input_tokens":3,"output_tokens":4}}'; }
while read -r l; do case "$l" in *'"type":"user"'*) rec "$l"; started "$l"; done_;; esac; done"#;

#[test]
fn an_agents_turn_is_reported_with_its_text() {
    let f = fx(DONE);
    let id = f.agent(Access::Edit);
    assert_eq!(f.turns(), [""; 0]);
    f.send(&id, "go").unwrap();
    assert!(!f.until(ChatState::Finished).meta.unseen);
    assert_eq!(f.until_turns(2), ["start", "ok done 7"]);
    assert!(lock(&f.host.turns).iter().all(|(chat, _)| *chat == id));
    assert!(told(&f).is_empty());
    f.send(&id, "again").unwrap();
    assert_eq!(f.until_turns(4)[2..], ["start", "ok done 7"]);
    // The process at rest ends without a word.
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.turns().len(), 4);
}

#[test]
fn a_turn_tells_which_commands_have_ended() {
    let script = r#"
call() { echo '{"type":"assistant","parent_tool_use_id":'${3:-null}',"message":{"id":"m","content":[{"type":"tool_use","id":"'$1'","name":"Bash","input":{"command":"'"$2"'"}}]}}'; }
back() { echo '{"type":"user","parent_tool_use_id":'${5:-null}',"message":{"content":[{"type":"tool_result","tool_use_id":"'$1'","is_error":'$2',"content":"'"$3"'"}]},"tool_use_result":'${4:-null}'}'; }
read -r l; call a "go test"; back a false ok; call b "go test ./b"; back b true "Exit code 1 FAIL"
call c rm; back c true "Permission to use Bash has been denied"
call d "go test ./d"; back d false started '{"backgroundTaskId":"x"}'
call e "go test ./e" '"t1"'; back e false ok null '"t1"'
echo '{"type":"assistant","wire_tool_inputs":{"g":{"command":"cd /w && go test"}},"message":{"id":"m","content":[{"type":"tool_use","id":"g","name":"Bash","input":{"command":"go test"}}]}}'; back g false ok
call f "go test ./f"
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'; read -r l"#;
    let ran = |access| {
        let f = fx(script);
        f.send(&f.agent(access), "go").unwrap();
        f.until_turns(2);
        let ran = f.end(1).answers[0].ran.clone();
        ran.into_iter()
            .map(|r| (r.command, r.ok))
            .collect::<Vec<_>>()
    };
    let known = [
        ("go test".into(), true),
        ("go test ./b".into(), false),
        // As the agent wrote it.
        ("cd /w && go test".into(), true),
    ];
    assert_eq!(ran(Access::Commands), known);
    // Nobody asks what the others run.
    assert_eq!(ran(Access::Edit), []);
}

#[test]
fn a_turn_that_no_pipeline_heard_is_told_like_any_other() {
    let f = fx(DONE);
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    f.until_turns(2);
    assert!(f.m.active().is_empty());
    f.m.unheard(&id, false);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);
    assert!(f.snap(&id).meta.unseen);
    assert_eq!(f.m.active()[0].state, ChatState::Finished);

    // Not to who looks at it, nor once another turn has begun.
    f.m.watch(Some(&id));
    assert!(f.m.active().is_empty());
    f.m.unheard(&id, false);
    f.m.watch(None);
    assert!(!f.snap(&id).meta.unseen && told(&f).len() == 1);
    // The failure it is told of is over.
    f.m.unheard(&id, true);
    f.m.unheard("nobody", false);
    assert!(f.m.active().is_empty() && told(&f).len() == 1);

    let f = fx("read -r l; exit 1");
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    f.until_turns(2);
    f.m.unheard(&id, true);
    assert_eq!(told(&f), [(ChatState::Failed, None)]);
    assert!(f.snap(&id).meta.unseen);
}

#[test]
fn a_good_answer_before_a_lost_message_is_told_too() {
    // What `unheard` is told of the last end, and in which state.
    let give_back = |f: &Fx, id: &str, state: ChatState| {
        let end = lock(&f.host.turns).last().unwrap().1.clone().unwrap();
        assert_eq!(f.snap(id).meta.state, state);
        assert!(!end.stopped);
        f.m.unheard(id, end.error.is_some());
    };
    // The process died between the turns.
    let (f, id) = waits("exit 1");
    f.until_turns(2);
    give_back(&f, &id, ChatState::NotRunning);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);
    assert!(f.snap(&id).meta.unseen);
    // Once: what comes later is of something else.
    f.m.unheard(&id, true);
    assert_eq!(told(&f).len(), 1);

    // Another process took over, its turn ended well, and it died too.
    let (f, id) = waits(DEAF);
    f.eventually("deaf", || f.host.dir.join("deaf").exists());
    f.send(&id, "three").unwrap();
    f.send(&id, "four").unwrap();
    f.until_turns(2);
    give_back(&f, &id, ChatState::NotRunning);
    assert_eq!(told(&f), [(ChatState::Finished, None)]);

    // The turn after it died too: that is a failure.
    let (f, id) = waits(r#"started "$l"; exit 1"#);
    f.until_turns(2);
    give_back(&f, &id, ChatState::Failed);
    assert_eq!(told(&f), [(ChatState::Failed, None)]);

    // The user has written since: that turn has its own end.
    let (f, id) =
        waits(r#"[ "$(wc -l < "$OUT/starts")" -gt 1 ] || exit 1; while read -r l; do :; done"#);
    f.until_turns(2);
    f.send(&id, "three").unwrap();
    f.m.unheard(&id, false);
    assert!(told(&f).is_empty());

    // Only the background work died, whose turn was told already; that a
    // message was given back before does not matter.
    let (f, id) = in_background(
        r#"until [ -f "$OUT/go" ]; do sleep 0.02; done; exit 3"#,
        STOP_TIMEOUT,
    );
    lock(&*f.m.get(&id).unwrap()).queue.push(QueuedMessage {
        id: "q".into(),
        text: "old".into(),
        held: true,
    });
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    f.until_turns(3);
    give_back(&f, &id, ChatState::NotRunning);
    assert!(told(&f).is_empty());
}

#[test]
fn an_agents_request_is_news() {
    let f = fx(r#"read -r l; ask r1 Bash t1 '{"command":"x"}'; read -r l"#);
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    assert_eq!(told(&f), [(ChatState::NeedsYou, Some(Ask::Permission))]);
    let title = lock(&f.host.told)[0].title.clone();
    assert_eq!(title.as_deref(), Some("Architect"));
    assert_eq!(f.m.active()[0].title.as_deref(), Some("Architect"));
    assert!(f.m.active()[0].agent);
}

#[test]
fn a_waiting_message_delays_the_end() {
    let f = fx(QUEUE);
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    f.send(&id, "end").unwrap();
    f.eventually("both ended", || {
        let s = f.snap(&id);
        s.meta.queue.is_empty() && s.meta.state == ChatState::Finished
    });
    assert_eq!(f.turns(), ["start", "ok  0"]);
    assert!(told(&f).is_empty());
}

#[test]
fn a_joined_end_has_the_answers_of_all_its_turns() {
    let f = fx(&format!(
        r#"{}
say_() {{ echo '{{"type":"result","subtype":"success","is_error":false,"result":"'$1'"}}'; }}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
say_ first; life $u started; read -r l; uuid_of "$l" uuid
say_ second; life $u started; say_ third; read -r l"#,
        queue_lib()
    ));
    let id = f.agent(Access::Edit);
    for text in ["one", "two", "three"] {
        f.send(&id, text).unwrap();
    }
    f.until_turns(2);
    let end = f.end(1);
    let texts: Vec<_> = end.answers.iter().map(|a| &a.text).collect();
    assert_eq!(texts, ["first", "second", "third"]);
    assert!(end.answers.iter().all(|a| a.read.len() == 1));
}

#[test]
fn an_end_names_what_was_read_and_what_waits() {
    let tell = |f: &Fx, id: &str, text: &str| f.m.send_to_agent(id, &issue("K-1"), text);
    // The first turn fails, and the second one reads the waiting message.
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
stopped; life $u started; ok; read -r l; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.agent(Access::Edit);
    let one = tell(&f, &id, "one").unwrap();
    let two = tell(&f, &id, "two").unwrap();
    assert_eq!((one.turn, two.turn), (1, 1));
    f.until_turns(4);
    let (first, second) = (f.end(1), f.end(3));
    assert_eq!((first.turn, second.turn), (1, 2));
    assert_eq!(first.answers[0].read, [one.message]);
    assert_eq!(first.waiting, std::slice::from_ref(&two.message));
    assert_eq!(second.answers[0].read, [two.message]);
    assert!(second.waiting.is_empty());
    // Claude never said that it has read this one, but it has answered it.
    let three = tell(&f, &id, "three").unwrap();
    assert_eq!(three.turn, 3);
    f.until_turns(6);
    assert_eq!(f.end(5).answers[0].read, [three.message]);

    // Given back with the process: neither read nor waiting.
    let (f, id) = waits("exit 1");
    f.until_turns(2);
    let (end, queue) = (f.end(1), f.snap(&id).meta.queue);
    assert_eq!(end.answers[0].read.len(), 1);
    assert!(!end.answers[0].read.contains(&queue[0].id));
    assert!(end.waiting.is_empty());
}

#[test]
fn a_stop_names_the_turn_that_is_to_end() {
    let f = fx_with(
        r#"read -r l; started "$l"; sleep 30"#,
        Duration::from_millis(100),
    );
    let id = f.agent(Access::Edit);
    assert_eq!(f.m.stop(&id), Ok(0));
    let sent = f.m.send_to_agent(&id, &issue("K-1"), "go").unwrap();
    assert_eq!(f.m.stop(&id), Ok(sent.turn));
    f.until_turns(2);
    let end = f.end(1);
    assert_eq!(end.turn, sent.turn);
    assert_eq!(f.m.stop(&id), Ok(sent.turn));
}

/// The first turn of an agent's chat has failed while `two` waited; what
/// `claude` does next is `rest`, once the file `go` is there.
fn fails_and_waits(rest: &str) -> (Fx, String, Taken) {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
stopped; until [ -f "$OUT/go" ]; do sleep 0.02; done; {rest}"#,
        queue_lib()
    ));
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    let two = f.m.send_to_agent(&id, &issue("K-1"), "two").unwrap();
    assert_eq!(f.until_turns(2), ["start", "error"]);
    assert_eq!(f.end(1).waiting, std::slice::from_ref(&two.message));
    (f, id, two)
}

#[test]
fn a_turn_that_was_promised_ends_even_if_it_never_starts() {
    for (rest, how) in [
        ("exit 1", "died"),
        ("life $u cancelled; read -r l", "error"),
    ] {
        let (f, id, _) = fails_and_waits(rest);
        assert!(f.m.quiet_for(&id).is_some());
        std::fs::write(f.host.dir.join("go"), "").unwrap();
        assert_eq!(f.until_turns(3), ["start", "error", how]);
        assert_eq!(f.end(2).turn, 2);
        assert!(f.end(2).waiting.is_empty());
        assert_eq!(f.queue(&id), [held("two")]);
        f.m.shutdown(Duration::ZERO);
        assert_eq!(f.turns().len(), 3);
    }
    // One that is stopped, and one that starts after all.
    let (f, id, _) = fails_and_waits("read -r l");
    assert_eq!(f.m.stop(&id), Ok(2));
    assert_eq!(f.turns(), ["start", "error", "stopped"]);
    let (f, _, two) = fails_and_waits("life $u started; ok; read -r l");
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert_eq!(f.until_turns(4), ["start", "error", "start", "ok  0"]);
    assert_eq!(f.end(3).answers[0].read, [two.message]);
}

#[test]
fn a_stopped_end_says_of_no_message_that_it_waits() {
    // The end comes before the word that the message was given back.
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
read -r l; stopped; life $u cancelled; read -r l"#,
        queue_lib()
    ));
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    let two = f.m.send_to_agent(&id, &issue("K-1"), "two").unwrap();
    f.m.stop(&id).unwrap();
    assert_eq!(f.until_turns(2), ["start", "stopped"]);
    assert!(f.end(1).waiting.is_empty());
    assert!(!f.end(1).answers[0].read.contains(&two.message));
    f.eventually("given back", || f.queue(&id) == [held("two")]);
    assert_eq!(f.turns().len(), 2);
}

/// An agent's turn has said `done`, and `two` is still in the queue then.
/// What `claude` does next is `rest`.
fn waits(rest: &str) -> (Fx, String) {
    let first = r#"read -r l; rec "$l"; started "$l"; read -r l
echo '{"type":"result","subtype":"success","is_error":false,"result":"done","usage":{"input_tokens":3,"output_tokens":4}}'"#;
    let f = fx(&format!("{first}\n{rest}"));
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    (f, id)
}

/// Takes no more messages, though it lives; the process after it reads two
/// and exits.
const DEAF: &str = r#"if [ "$(wc -l < "$OUT/starts")" -gt 1 ]; then exit; fi
exec 0<&-; touch "$OUT/deaf"; exec sleep 30"#;

#[test]
fn an_end_does_not_wait_for_a_message_that_never_comes() {
    // The process dies: the turn was good all the same.
    let (f, id) = waits("exit 1");
    assert_eq!(f.until_turns(2), ["start", "ok done 7"]);
    assert!(f.end(1).waiting.is_empty());
    assert_eq!(f.queue(&id), [held("two")]);
    assert!(told(&f).is_empty());

    // The user has stopped it before that.
    let (f, id) = waits("read -r l; exit 1");
    f.until(ChatState::Finished);
    f.m.stop(&id).unwrap();
    assert_eq!(f.until_turns(2), ["start", "stopped"]);

    // It takes no more messages, and the next one starts another process: the
    // end names who has read what, and `two` is nowhere.
    let (f, id) = waits(DEAF);
    f.eventually("deaf", || f.host.dir.join("deaf").exists());
    f.send(&id, "three").unwrap();
    // The new process waits for a second message, as the first one did.
    f.send(&id, "four").unwrap();
    assert_eq!(f.until_turns(2), ["start", "ok done 14"]);
    assert_eq!(f.queue(&id)[0], held("two"));
    let end = f.end(1);
    assert!(end.waiting.is_empty() && end.answers.len() == 2);
    assert!(end.answers.iter().all(|a| a.read.len() == 1));

    // The message is dropped.
    let (f, id) = waits(
        r#"while [ ! -f "$OUT/go" ]; do sleep 0.02; done
u=${l#*\"uuid\":\"}; echo '{"type":"command_lifecycle","state":"cancelled","command_uuid":"'${u%%\"*}'"}'; read -r l"#,
    );
    f.until(ChatState::Finished);
    assert_eq!(f.turns(), ["start"]);
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert_eq!(f.until_turns(2), ["start", "ok done 7"]);
    assert_eq!(f.queue(&id), [held("two")]);

    // The user deletes the chat, and the message with it.
    let (f, id) = waits("read -r l");
    f.until(ChatState::Finished);
    f.m.delete(&id).unwrap();
    assert_eq!(f.turns(), ["start", "stopped"]);
    // jirmux quits: the pipelines hear nothing any more.
    let (f, _) = waits("read -r l");
    f.until(ChatState::Finished);
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.turns(), ["start", "ok done 7"]);
}

#[test]
fn a_message_a_dying_process_does_not_take_is_lost_not_refused() {
    // In a turn, whose end is still to come.
    let f = fx(
        r#"read -r l; rec "$l"; started "$l"; exec 0<&-; touch "$OUT/deaf"
until [ -f "$OUT/go" ]; do sleep 0.02; done; ok; exit 3"#,
    );
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    f.eventually("deaf", || f.host.dir.join("deaf").exists());
    let two = f.m.send_to_agent(&id, &issue("K-1"), "two").unwrap();
    assert_eq!((two.turn, f.turns()), (1, vec!["start".to_string()]));
    // The user is told, and keeps the text.
    assert_eq!(f.send(&id, "three").unwrap_err().code, "died");
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert_eq!(f.until_turns(2), ["start", "ok  0"]);
    let end = f.end(1);
    assert!(end.waiting.is_empty() && !end.answers[0].read.contains(&two.message));
    assert!(f.queue(&id).is_empty());

    // Between two turns, while a request is open: no other end would tell.
    let request = r#"read -r l; rec "$l"; started "$l"; ask r1 Bash t1 '{"command":"x"}'; ok"#;
    for (rest, how) in [
        (r#"exec 0<&-; touch "$OUT/ready"; sleep 30"#, "error"),
        (r#"touch "$OUT/ready"; read -r l; exit 3"#, "died"),
    ] {
        let f = fx(&format!("{request}; {rest}"));
        let id = f.agent(Access::Edit);
        f.send(&id, "one").unwrap();
        f.until_turns(2);
        f.eventually("ready", || f.host.dir.join("ready").exists());
        let two = f.m.send_to_agent(&id, &issue("K-1"), "two").unwrap();
        assert_eq!(f.until_turns(3), ["start", "ok  0", how]);
        assert_eq!((f.end(2).turn, two.turn), (2, 2));
    }
}

#[test]
fn a_dead_process_and_a_stop_are_told_apart() {
    let f = fx(r#"read -r l; started "$l"; exit 3"#);
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    assert_eq!(f.until_turns(2), ["start", "died"]);
    assert!(f.snap(&id).meta.error.is_some());
    assert!(told(&f).is_empty());

    // Claude Code ends the turn itself, or is killed.
    for body in [
        r#"read -r l; started "$l"; read -r l; stopped; read -r l"#,
        r#"read -r l; started "$l"; sleep 30"#,
    ] {
        let f = fx_with(body, Duration::from_millis(100));
        let id = f.agent(Access::Edit);
        f.send(&id, "go").unwrap();
        f.m.stop(&id).unwrap();
        assert_eq!(f.until_turns(2), ["start", "stopped"]);
        f.m.shutdown(Duration::ZERO);
        assert_eq!(f.turns().len(), 2);
    }
}

#[test]
fn a_quit_ends_an_agents_turn() {
    let f = fx(r#"read -r l; started "$l"; sleep 30"#);
    let id = f.agent(Access::Read);
    f.send(&id, "go").unwrap();
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.turns(), ["start", "stopped"]);
    // The callbacks of the process that was replaced are not heard.
    f.eventually("gone", || !f.m.is_running(&id));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(f.turns().len(), 2);
}

#[test]
fn a_turn_that_starts_while_jirmux_quits_is_stopped_too() {
    let f = fx(&format!(
        r#"{}
read -r l; case "$l" in *busy*) sleep 30;; esac
uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
touch "$OUT/ready"; read -r l; ok; life $u started; sleep 30"#,
        queue_lib()
    ));
    // The quit waits for this chat all along: it would not wait for the
    // agent's if it looked between the two turns.
    f.send(&f.chat(), "busy").unwrap();
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    // The grace is for the turns, not for a slow start of the process.
    f.eventually("both read", || f.host.dir.join("ready").exists());
    f.m.shutdown(Duration::from_secs(1));
    assert_eq!(f.turns(), ["start", "stopped", "start", "stopped"]);
}

#[test]
fn a_turn_that_changes_nothing_on_screen_is_reported() {
    // The request of a background agent stays open between the turns.
    let f = fx(r#"read -r l; started "$l"
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","agent_id":"a","input":{"command":"x"}}}'
ok; echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}}}'; read -r l"#);
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    assert_eq!(f.until_turns(3), ["start", "ok  0", "start"]);
}

#[test]
fn a_failed_turn_is_reported_before_a_waiting_message() {
    let f = fx(&format!(
        r#"{}
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
stopped; life $u started; ok; read -r l"#,
        queue_lib()
    ));
    let id = f.agent(Access::Edit);
    f.send(&id, "one").unwrap();
    f.send(&id, "two").unwrap();
    assert_eq!(f.until_turns(4), ["start", "error", "start", "ok  0"]);
}

#[test]
fn a_failed_start_is_reported() {
    let f = fx("");
    std::fs::remove_file(&f.host.bin).unwrap();
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    assert_eq!(f.turns(), ["start", "not_found"]);
    f.send(&id, "go").unwrap();
    assert_eq!(f.turns().len(), 4);
}

#[test]
fn an_ordinary_chat_reports_nothing() {
    let f = fx(DONE);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    assert!(f.until(ChatState::Finished).meta.unseen);
    f.m.shutdown(Duration::ZERO);
    assert!(f.turns().is_empty());
}

#[test]
fn an_agents_chat_is_not_the_draft() {
    let f = fx(DONE);
    let id = f.agent(Access::Read);
    let draft = f.chat();
    assert_ne!(id, draft);
    assert_eq!(f.chat(), draft);
    let title_in = |m: &Manager, indexed| {
        let all = m.list("K-1", indexed);
        all.into_iter().find(|s| s.id == id).unwrap().title
    };
    assert_eq!(title_in(&f.m, vec![]).as_deref(), Some("Architect"));
    // From the index too, also before the chat was opened.
    let indexed = || {
        vec![ChatSummary {
            id: id.clone(),
            title: Some("go".into()),
            last_activity: None,
            user_messages: 1,
            state: ChatState::NotRunning,
        }]
    };
    assert_eq!(title_in(&f.m, indexed()).as_deref(), Some("Architect"));
    let again = restart(&f, &id);
    assert_eq!(title_in(&again, indexed()).as_deref(), Some("Architect"));
}

/// The arguments of the last start.
fn last_args(f: &Fx) -> String {
    f.file("args").lines().last().unwrap().to_string()
}

#[test]
fn a_read_only_chat_keeps_its_mode() {
    let f = fx(
        r#"while read -r l; do printf '%s\n' "$l" >> "$OUT/in"; case "$l" in *'"type":"user"'*)
rec "$l"; started "$l"
echo '{"type":"system","subtype":"status","permissionMode":"auto"}'
echo '{"type":"control_response","response":{"subtype":"error","request_id":"mode:auto:1","error":"no"}}'
say m1 hi; ok;; esac; done"#,
    );
    let id = f.agent(Access::Read);
    let fixed = |m: &Manager| {
        let meta = m.snapshot(&id, 10).unwrap().meta;
        assert!(meta.read_only);
        assert_eq!((meta.mode.as_str(), meta.pending_mode), ("manual", None));
        for mode in ["auto", "manual", "plan"] {
            assert_eq!(m.set_mode(&id, mode).unwrap_err().code, "fixed_mode");
        }
    };
    fixed(&f.m);
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    fixed(&f.m);
    assert!(last_args(&f).contains("--permission-mode dontAsk"));
    f.stop_idle(&id);

    // Neither the transcript nor a saved mode counts, now or later.
    append(&f, &id, &mode_line("auto"));
    fixed(&f.m);
    lock(&f.host.modes).insert(
        id.clone(),
        SavedMode {
            mode: "auto".into(),
            before_plan: "auto".into(),
            since: 0,
            agent: Some(false),
        },
    );
    let again = restart(&f, &id);
    fixed(&again);
    again.send(&id, &issue("K-1"), "more").unwrap();
    f.lines_of("starts", 2);
    let args = last_args(&f);
    assert!(args.contains("--permission-mode dontAsk"), "{args}");
    assert!(args.contains("--strict-mcp-config"), "{args}");
    assert!(args.contains(&format!("--resume {id}")), "{args}");
    assert!(!f.file("in").contains("set_permission_mode"));
    again.shutdown(Duration::ZERO);
}

#[test]
fn an_agent_that_edits_keeps_its_bans() {
    let f = fx(LOOP_OK);
    let id = f.agent(Access::Edit);
    f.m.set_mode(&id, "acceptEdits").unwrap();
    assert!(!f.snap(&id).meta.read_only);
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    f.stop_idle(&id);
    f.send(&id, "more").unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.file("starts").lines().count(), 2);
    for args in f.file("args").lines() {
        assert!(args.contains("--permission-mode acceptEdits"), "{args}");
        assert!(args.contains("Bash(git push*)"), "{args}");
    }
}

#[test]
fn an_answer_does_not_widen_a_read_only_chat() {
    let f = fx(r#"read -r l; rec "$l"; started "$l"
ask r1 Bash t1 '{"command":"npm test"}' '[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test"}],"behavior":"allow","destination":"session"}]'
read -r a; printf '%s\n' "$a" >> "$OUT/answers"
ask r2 ExitPlanMode t2 '{"plan":"P"}'
read -r a; printf '%s\n' "$a" >> "$OUT/answers"; ok; read -r l"#);
    let id = f.agent(Access::Read);
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    let request = f.open_request(&id);
    assert!(f.m.answer(&id, &request, Answer::AllowInChat).is_err());
    f.m.answer(&id, &request, Answer::Allow).unwrap();
    f.eventually("the plan", || f.snap(&id).meta.asks == Some(Ask::Plan));
    f.m.answer(&id, &f.open_request(&id), Answer::Approve)
        .unwrap();
    f.until(ChatState::Finished);
    let answers = f.file("answers");
    assert_eq!(answers.matches("\"allow\"").count(), 2);
    assert!(!answers.contains("updatedPermissions"), "{answers}");
    assert_eq!(f.snap(&id).meta.mode, "manual");
}

#[test]
fn the_pipeline_sends_nothing_to_a_chat_without_an_agent() {
    let f = fx(LOOP_OK);
    let to_agent = |id: &str| f.m.send_to_agent(id, &issue("K-1"), "go");
    // The record and the mark are both lost: it passes for the user's own.
    let own = f.chat();
    let e = to_agent(&own).unwrap_err();
    assert_eq!(e, lost_record());
    assert!(!f.m.is_running(&own) && f.snap(&own).items.is_empty());
    assert_eq!(to_agent("nobody").unwrap_err().code, "gone");
    let id = f.agent(Access::Read);
    to_agent(&id).unwrap();
    f.until(ChatState::Finished);
    assert!(last_args(&f).contains("dontAsk"));
}

#[test]
fn an_agents_chat_never_becomes_an_ordinary_one() {
    for access in [Access::Read, Access::Edit] {
        let f = fx(LOOP_OK);
        let id = f.agent(access);
        f.send(&id, "go").unwrap();
        f.until(ChatState::Finished);
        f.m.shutdown(Duration::ZERO);

        // The records cannot be read: once they can, the chat is back.
        f.set_unreadable(true);
        let again = restart(&f, &id);
        assert!(again.snapshot(&id, 10).is_err());
        assert!(again.send(&id, &issue("K-1"), "x").is_err());
        // The user's new chats go on.
        let own = again.create("K-1");
        again.send(&own, &issue("K-1"), "x").unwrap();
        f.lines_of("starts", 2);
        f.set_unreadable(false);
        assert!(again.snapshot(&id, 10).is_ok());

        // This one is lost.
        lock(&f.host.agents).clear();
        let again = restart(&f, &id);
        let e = again.send(&id, &issue("K-1"), "x").unwrap_err();
        assert_eq!(e, lost_record());
        assert_eq!(e.code, "no_agent");
        let to_agent = again.send_to_agent(&id, &issue("K-1"), "x");
        assert_eq!(to_agent.unwrap_err(), e);
        assert_eq!(again.snapshot(&id, 10).unwrap_err(), e);
        assert!(!again.has_transcript(&id));
        assert_eq!(f.file("starts").lines().count(), 2);
        // What it advises works.
        assert!(e.message.contains("Delete the chat"));
        again.delete(&id).unwrap();
        assert_eq!(again.snapshot(&id, 10).unwrap_err().code, "gone");
    }
}

#[test]
fn the_users_chats_open_when_the_records_of_agents_are_broken() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.host.saved_mode(&id).unwrap().agent, Some(false));
    f.set_unreadable(true);
    let again = restart(&f, &id);
    // The fake writes down only what the user sent.
    assert_eq!(again.snapshot(&id, 10).unwrap().items.len(), 1);
    again.send(&id, &issue("K-1"), "more").unwrap();
    f.lines_of("starts", 2);
    again.shutdown(Duration::ZERO);

    // Not known to be the user's: saved before there were agents, or never.
    lock(&f.host.modes).get_mut(&id).unwrap().agent = None;
    let e = restart(&f, &id).snapshot(&id, 10).unwrap_err();
    assert_eq!(e.message, "unreadable");
    lock(&f.host.modes).clear();
    let e = restart(&f, &id).snapshot(&id, 10).unwrap_err();
    assert_eq!(e.message, "unreadable");
    // Once they can be read again it opens, and gets its mark.
    f.set_unreadable(false);
    restart(&f, &id).set_mode(&id, "plan").unwrap();
    assert_eq!(f.host.saved_mode(&id).unwrap().agent, Some(false));
}

#[test]
fn an_agent_whose_mark_cannot_be_saved_gets_no_chat() {
    let f = fx(LOOP_OK);
    let fails = &f.host.no_modes;
    fails.store(true, std::sync::atomic::Ordering::SeqCst);
    let made =
        f.m.create_agent(agent_chat(Access::Edit), ModelChoice::default());
    assert_eq!(made.unwrap_err().message, "disk full");
    assert!(f.m.list("K-1", vec![]).is_empty());
    assert_eq!(f.file("starts"), "");
}

#[test]
fn a_stop_between_turns_takes_the_waiting_message_back() {
    for (after, timeout) in [
        // Claude Code gives the message back.
        ("read -r l; life $w cancelled; stopped; read -r l", 5000),
        // It has just started it.
        ("read -r l; life $w started; stopped; read -r l", 5000),
        // It does not react, and is killed.
        ("sleep 30", 100),
    ] {
        let body = format!(
            r#"{}
read -r l; rec "$l"; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid; w=$u
ok; {after}"#,
            queue_lib()
        );
        let f = fx_with(&body, Duration::from_millis(timeout));
        let id = f.agent(Access::Edit);
        f.send(&id, "one").unwrap();
        f.send(&id, "two").unwrap();
        f.until(ChatState::Finished);
        assert_eq!(f.turns(), ["start"]);
        f.m.stop(&id).unwrap();
        assert_eq!(f.until_turns(2), ["start", "stopped"], "{after}");
        if !after.contains("started") {
            assert_eq!(f.queue(&id), [held("two")], "{after}");
        }
        f.eventually("rest", || f.snap(&id).meta.state != ChatState::Working);
        assert_eq!(f.snap(&id).meta.error, None, "{after}");
        f.m.shutdown(Duration::ZERO);
        assert_eq!(f.turns().len(), 2, "{after}");
    }
}

#[test]
fn an_agent_that_cannot_be_saved_gets_no_chat() {
    let f = fx(LOOP_OK);
    f.set_unreadable(true);
    let made =
        f.m.create_agent(agent_chat(Access::Read), ModelChoice::default());
    assert!(made.is_err());
    assert!(f.m.list("K-1", vec![]).is_empty());
}

#[test]
fn an_agents_model_is_used_from_the_start() {
    let f = fx(LOOP_OK);
    let make = |model| f.m.create_agent(agent_chat(Access::Read), model);
    assert!(make(pick("--x", "high")).is_err());
    let id = make(pick("opus", "high")).unwrap();
    assert_eq!(f.snap(&id).meta.model, pick("opus", "high"));
    assert_eq!(
        f.host.saved_model(&id).unwrap().choice.model.unwrap(),
        "opus"
    );
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    assert!(last_args(&f).contains("--model opus --effort high"));
    f.stop_idle(&id);
    f.m.set_model(&id, pick("haiku", "low")).unwrap();
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    assert!(last_args(&f).contains("--model haiku --effort low"));
}

#[test]
fn quiet_for_counts_only_silent_work() {
    let f = fx(r#"read -r l; started "$l"
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[{"id":"b"}]}'; read -r l; started "$l"
echo '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'; read -r l; started "$l"
echo '{"type":"nothing_to_show"}'; ask r1 Bash t1 '{"command":"x"}'; read -r l; ok; read -r l"#);
    let id = f.agent(Access::Edit);
    assert_eq!(f.m.quiet_for(&id), None);
    assert_eq!(f.m.quiet_for("unknown"), None);
    let silent = |beside_work: bool| {
        f.eventually("silent", || {
            f.m.quiet_for(&id)
                .is_some_and(|q| q.beside_work == beside_work && q.time > Duration::from_millis(50))
        });
    };
    f.send(&id, "go").unwrap();
    // The turn may hang beside a server that never ends.
    silent(true);
    f.send(&id, "a").unwrap();
    silent(false);
    f.send(&id, "b").unwrap();
    f.until(ChatState::NeedsYou);
    assert_eq!(f.m.quiet_for(&id), None);
    f.m.answer(&id, &f.open_request(&id), Answer::Allow)
        .unwrap();
    f.until(ChatState::Finished);
    assert_eq!(f.m.quiet_for(&id), None);
}

#[test]
fn quiet_for_counts_the_wait_for_a_message_that_never_starts() {
    // Beside background work too: no turn waits for it here.
    let (f, id) = waits(
        r#"echo '{"type":"system","subtype":"background_tasks_changed","tasks":[{"id":"b"}]}'
until [ -f "$OUT/say" ]; do sleep 0.02; done
echo '{"type":"nothing_to_show"}'; read -r l; stopped"#,
    );
    f.until(ChatState::Finished);
    let quiet = || f.m.quiet_for(&id).expect("a held end counts");
    f.eventually("silent", || quiet().time > Duration::from_millis(300));
    assert!(!quiet().beside_work);
    // Whatever comes is a sign of life.
    std::fs::write(f.host.dir.join("say"), "").unwrap();
    f.eventually("heard", || quiet().time < Duration::from_millis(200));
    assert_eq!(f.turns(), ["start"]);
    // The user's way on.
    f.m.stop(&id).unwrap();
    assert_eq!(f.until_turns(2), ["start", "stopped"]);
    assert_eq!(f.m.quiet_for(&id), None);
}

#[test]
fn nothing_starts_after_the_shutdown() {
    let f = fx(LOOP_OK);
    let agent = agent_chat(Access::Read);
    let unused = f.m.create_agent(agent, ModelChoice::default()).unwrap();
    let rests = f.chat();
    f.send(&rests, "one").unwrap();
    f.until(ChatState::Finished);
    f.m.shutdown(Duration::from_secs(1));
    let feed = f.snap(&rests).items.len();
    for id in [&rests, &unused] {
        let e = f.send(id, "two").unwrap_err();
        assert_eq!(e.code, "quitting");
        assert!(!f.m.is_running(id));
    }
    // The message was not taken: no turn is told of, nothing is shown.
    assert!(lock(&f.host.turns).is_empty());
    assert_eq!(f.snap(&rests).items.len(), feed);
    assert_eq!(f.file("starts").lines().count(), 1);
}

#[test]
fn a_chat_has_a_transcript_once_claude_wrote_one() {
    let f = fx(LOOP_OK);
    let id = f.chat();
    assert!(!f.m.has_transcript(&id));
    assert!(!f.m.has_transcript("nobody"));
    f.send(&id, "one").unwrap();
    f.until(ChatState::Finished);
    assert!(f.m.has_transcript(&id));
}

/// `tasks` tells what runs in the background: a list of JSON objects.
const TASKS: &str = r#"tasks() { echo '{"type":"system","subtype":"background_tasks_changed","tasks":['$1']}'; }
wake() { echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"w1"}}}'; }
"#;

/// Its first turn has ended, and a command of its own group goes on, whose
/// pid is in the file `pid`.
fn in_background(after: &str, timeout: Duration) -> (Fx, String) {
    let f = fx_with(
        &format!(
            r#"{TASKS}read -r l; rec "$l"; started "$l"; set -m; sleep 60 & echo $! > "$OUT/pid"; set +m
tasks '{{"task_id":"b"}}'; ok
{after}"#
        ),
        timeout,
    );
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    assert_eq!(f.until_turns(2)[..2], ["start", "on "]);
    (f, id)
}

#[test]
fn an_agents_turn_ends_with_its_background_work_told() {
    let (f, id) = in_background(
        r#"until [ -f "$OUT/go" ]; do sleep 0.02; done; tasks ''; wake; ok; read -r l"#,
        STOP_TIMEOUT,
    );
    f.stop_idle(&id);
    assert!(f.m.is_running(&id));
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert_eq!(f.until_turns(4), ["start", "on ", "start", "ok  0"]);
    assert!(told(&f).is_empty());
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.turns().len(), 4);
}

#[test]
fn quiet_for_counts_the_wait_for_background_work() {
    let (f, id) = in_background(
        r#"until [ -f "$OUT/go" ]; do sleep 0.02; done
echo '{"type":"assistant","parent_tool_use_id":"t1","message":{"id":"s1","content":[]}}'
until [ -f "$OUT/end" ]; do sleep 0.02; done; tasks ''; read -r l"#,
        STOP_TIMEOUT,
    );
    let quiet = || {
        let quiet = f.m.quiet_for(&id).unwrap();
        // The turn is over: it is the work itself that is waited for.
        assert!(!quiet.beside_work);
        quiet.time
    };
    f.eventually("silent", || quiet() > Duration::from_millis(300));
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    // The subagent says something.
    f.eventually("heard", || quiet() < Duration::from_millis(200));
    // It is over, and no turn begins.
    std::fs::write(f.host.dir.join("end"), "").unwrap();
    let chat = f.m.get(&id).unwrap();
    f.eventually("over", || !lock(&chat).background);
    f.eventually("silent", || quiet() > Duration::from_millis(300));
    assert_eq!(f.turns().len(), 2);
}

#[test]
fn a_stop_reaches_an_agents_background_work() {
    let pid = |f: &Fx| f.file("pid").trim().parse::<i32>().unwrap();
    // Between turns.
    let (f, id) = in_background("read -r l", STOP_TIMEOUT);
    assert_eq!(f.m.stop(&id), Ok(2));
    assert_eq!(f.turns(), ["start", "on ", "stopped"]);
    assert!(gone(pid(&f)));
    assert_eq!(f.snap(&id).meta.state, ChatState::NotRunning);
    f.m.stop(&id).unwrap();
    assert_eq!(f.turns().len(), 3);

    // In the turn that Claude has started; it reacts, or it does not.
    for (after, timeout) in [
        ("wake; read -r l; stopped; read -r l", 5000),
        ("wake; sleep 30", 100),
    ] {
        let (f, id) = in_background(after, Duration::from_millis(timeout));
        f.until_turns(3);
        f.m.stop(&id).unwrap();
        assert_eq!(f.until_turns(4), ["start", "on ", "start", "stopped"]);
        assert!(gone(pid(&f)), "{after}");
        f.eventually("over", || !f.m.is_running(&id));
    }
}

#[test]
fn a_denial_leaves_the_background_work() {
    let f = fx(&format!(
        r#"{TASKS}read -r l; rec "$l"; started "$l"; set -m; sleep 60 & echo $! > "$OUT/pid"; set +m
tasks '{{"task_id":"b"}}'; ask r1 Bash t1 '{{"command":"x"}}'; read -r l; stopped
until [ -f "$OUT/go" ]; do sleep 0.02; done; wake; read -r l; stopped; read -r l"#
    ));
    let id = f.agent(Access::Edit);
    f.send(&id, "go").unwrap();
    f.until(ChatState::NeedsYou);
    f.m.answer(&id, &f.open_request(&id), Answer::Deny).unwrap();
    assert_eq!(f.until_turns(2), ["start", "stopped"]);
    let pid = f.file("pid").trim().parse::<i32>().unwrap();
    assert!(f.m.is_running(&id) && !gone(pid));
    // Still to be stopped.
    assert!(lock(&f.host.turns)[1].1.as_ref().unwrap().background);
    std::fs::write(f.host.dir.join("go"), "").unwrap();
    assert_eq!(f.until_turns(3)[2], "start");
    f.m.stop(&id).unwrap();
    assert_eq!(f.until_turns(4)[3], "stopped");
    f.eventually("over", || !f.m.is_running(&id));
    assert!(gone(pid));
}

#[test]
fn a_stop_leaves_the_background_work_of_the_users_chat() {
    let f = fx(&format!(
        r#"{TASKS}read -r l; rec "$l"; started "$l"; tasks '{{"task_id":"b"}}'; ok
printf '%s\n' "$(command cat)" > "$OUT/in""#
    ));
    let id = f.chat();
    f.send(&id, "go").unwrap();
    f.until(ChatState::Finished);
    f.m.stop(&id).unwrap();
    assert!(f.m.is_running(&id));
    assert_eq!(f.snap(&id).meta.state, ChatState::Finished);
}

#[test]
fn a_process_that_dies_ends_the_background_work_once() {
    let (f, id) = in_background("exit 3", STOP_TIMEOUT);
    assert_eq!(f.until_turns(3), ["start", "on ", "died"]);
    f.m.stop(&id).unwrap();
    f.m.shutdown(Duration::ZERO);
    assert_eq!(f.turns().len(), 3);
}
