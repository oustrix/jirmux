use crate::chat::manager::Ran;
use std::collections::HashSet;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::SeqCst};

use super::*;
use crate::pipeline::agents::{Access, AgentStore};
use crate::pipeline::engine::PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};
use crate::pipeline::engine::Why;
use crate::pipeline::findings::tests::finding;
use crate::pipeline::findings::{Finding, Severity};
use crate::pipeline::places::PlaceState;
use crate::pipeline::result::StepResult;
use crate::pipeline::scheme::ResultKind;
use crate::testing::{git, script};
use crate::worktree;

const QUESTION: &str = "Which of the two?";
const SOLUTION: &str = "```jirmux-result\n{\"text\": \"One\", \"repos\": [{\"name\": \"api\"}], \"decisions\": []}\n```";
const CODE: &str = "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";
const NEEDS: &str =
    "```jirmux-result\n{\"needs_repos\": [{\"name\": \"web\", \"why\": \"the form\"}]}\n```";

/// What tells that a call began, and what lets it go on.
type Hold = (Sender<()>, Receiver<()>);

/// Chats are called `<KEY>-<step>-<number>`. Like the real one, it tells of
/// a turn from within `send` and `stop_chat`.
#[derive(Default)]
struct Fake {
    pipes: Mutex<Weak<Pipelines>>,
    config: Mutex<PipelineConfig>,
    plan: Mutex<Option<String>>,
    /// Else the default one.
    scheme: Mutex<Option<Scheme>>,
    analyses: Mutex<HashMap<String, i64>>,
    clock: AtomicI64,
    starts: Mutex<Vec<(String, Access)>>,
    sends: Mutex<Vec<(String, String)>>,
    stops: Mutex<Vec<String>>,
    /// A stopped turn goes on until the test ends it.
    slow_stop: AtomicBool,
    news: Mutex<Vec<(String, News, String)>>,
    turns: Mutex<HashSet<String>>,
    /// How many have ended.
    ended: Mutex<HashMap<String, u64>>,
    /// What the turn that runs will have read.
    unread: Mutex<HashMap<String, Vec<String>>>,
    quiet: Mutex<HashMap<String, Quiet>>,
    unheard: Mutex<Vec<(String, bool)>>,
    /// How `send` to a chat of this task fails.
    fails: Mutex<HashMap<String, &'static str>>,
    /// How many messages from now on are lost, as their process is dying: taken
    /// and never read. Outside a turn an end tells it (`died`).
    lost: AtomicI64,
    no_chats: AtomicBool,
    /// A whole turn comes before `start_chat` returns.
    eager: AtomicBool,
    crash: AtomicBool,
    /// `send` says that it began, and waits.
    hold: Mutex<Option<Hold>>,
    hold_plan: Mutex<Option<Hold>>,
    /// What comes of making worktrees; without it, a panic.
    made: Mutex<Option<Result<Vec<Place>, super::Hold>>>,
    hold_places: Mutex<Option<Hold>>,
    /// The reviews begun, with their tasks.
    reviews: Mutex<Vec<(String, Job)>>,
    /// How the next ones end; then with nothing found.
    reviewed: Mutex<VecDeque<Result<Vec<Finding>, Failure>>>,
    /// A review goes on until it is stopped, and for a while after that.
    long_review: AtomicBool,
    stopped_reviews: AtomicI64,
    /// The commands begun, with their tasks.
    commands: Mutex<Vec<(String, Task)>>,
    /// As with a review.
    long_command: AtomicBool,
    stopped_commands: AtomicI64,
    /// A file every command writes.
    leaves: Mutex<Option<&'static str>>,
    let_go: AtomicBool,
}

impl Fake {
    fn tell(&self, chat: &str, event: Event) {
        if let Some(pipes) = lock(&self.pipes).upgrade() {
            pipes.chat_event(chat, event);
        }
    }

    /// The one that runs, or the next one.
    fn turn(&self, chat: &str) -> u64 {
        lock(&self.ended).get(chat).copied().unwrap_or(0) + 1
    }

    fn begin_turn(&self, chat: &str) {
        if lock(&self.turns).insert(chat.into()) {
            let turn = self.turn(chat);
            self.tell(
                chat,
                Event::TurnStarted {
                    chat: chat.into(),
                    turn,
                },
            );
        }
    }

    fn end_turn(&self, chat: &str, text: &str, stopped: bool) {
        self.over(chat, text, None, stopped);
    }

    fn wait(&self, hold: &Mutex<Option<Hold>>) {
        let hold = lock(hold).take();
        if let Some((began, go)) = hold {
            began.send(()).unwrap();
            go.recv().unwrap();
            self.let_go.store(true, SeqCst);
        }
    }

    fn over(&self, chat: &str, text: &str, error: Option<ChatError>, stopped: bool) {
        assert!(lock(&self.turns).contains(chat), "{chat} is in no turn");
        let end = TurnEnd {
            error,
            stopped,
            ..TurnEnd::saying(chat, text)
        };
        self.end_with(end);
    }

    /// Its last answer has read all that was sent.
    fn end_with(&self, mut end: TurnEnd) {
        let chat = end.chat.clone();
        lock(&self.turns).remove(&chat);
        end.turn = self.turn(&chat);
        end.answers[0].read = lock(&self.unread).remove(&chat).unwrap_or_default();
        *lock(&self.ended).entry(chat.clone()).or_default() += 1;
        self.tell(&chat, Event::TurnEnded(end));
    }
}

impl World for Fake {
    fn config(&self) -> PipelineConfig {
        lock(&self.config).clone()
    }

    fn plan(&self, kind: TaskKind) -> Result<(Scheme, Vec<Agent>), String> {
        self.wait(&self.hold_plan);
        if let Some(e) = lock(&self.plan).clone() {
            return Err(e);
        }
        let agents = AgentStore::new("/nowhere".into()).list().unwrap();
        let scheme = lock(&self.scheme).clone();
        let scheme = match kind.ends_in_research() {
            true => Scheme::analytics(),
            false => scheme.unwrap_or_else(Scheme::plain),
        };
        Ok((scheme, agents.into_iter().map(|e| e.agent).collect()))
    }

    fn analysis(&self, key: &str) -> Option<(i64, PathBuf)> {
        let at = *lock(&self.analyses).get(key)?;
        Some((at, format!("/a/{key}.md").into()))
    }

    fn start_chat(&self, issue: &Issue, step: &PipeStep, agent: &Agent) -> Result<String, String> {
        if self.no_chats.load(SeqCst) {
            return Err("No chats today".into());
        }
        let mut starts = lock(&self.starts);
        let chat = format!("{}-{}-{}", issue.key, step.id, starts.len());
        starts.push((chat.clone(), agent.access));
        if self.eager.load(SeqCst) {
            self.begin_turn(&chat);
            self.end_turn(&chat, SOLUTION, false);
        }
        Ok(chat)
    }

    fn send(&self, chat: &str, issue: &Issue, text: &str) -> Result<Taken, ChatError> {
        lock(&self.sends).push((chat.into(), text.into()));
        self.wait(&self.hold);
        let turn = self.turn(chat);
        let died = ChatError::new("died", "it died");
        let lost = Taken {
            message: "lost".into(),
            turn,
        };
        if self.lost.fetch_sub(1, SeqCst) > 0 {
            // In a turn, the chat may still end it well.
            if !lock(&self.turns).contains(chat) {
                self.begin_turn(chat);
                self.over(chat, "", Some(died), false);
            }
            return Ok(lost);
        }
        match lock(&self.fails).get(&issue.key) {
            Some(&"panic") => panic!("send"),
            // Only in a turn, whose end the chat tells by itself.
            Some(&"died") => {
                self.over(chat, "", Some(died), false);
                return Ok(lost);
            }
            Some(code) => return Err(ChatError::new(code, format!("it {code}"))),
            None => {}
        }
        let mut unread = lock(&self.unread);
        let unread = unread.entry(chat.into()).or_default();
        let message = format!("{chat}-{turn}-{}", unread.len());
        unread.push(message.clone());
        if !self.eager.load(SeqCst) {
            self.begin_turn(chat);
        }
        Ok(Taken { message, turn })
    }

    fn stop_chat(&self, chat: &str) -> u64 {
        lock(&self.stops).push(chat.into());
        let turn = self.turn(chat);
        let runs = lock(&self.turns).contains(chat);
        if runs && !self.slow_stop.load(SeqCst) {
            self.end_turn(chat, "", true);
        }
        if runs { turn } else { turn - 1 }
    }

    fn unheard(&self, chat: &str, failed: bool) {
        lock(&self.unheard).push((chat.into(), failed));
    }

    fn quiet_for(&self, chat: &str) -> Option<Quiet> {
        lock(&self.quiet).get(chat).copied()
    }

    fn make_places(&self, _key: &str, wanted: &[WantedRepo]) -> Result<Vec<Place>, super::Hold> {
        self.wait(&self.hold_places);
        assert_eq!(wanted[0].name, "api");
        lock(&self.made).clone().expect("git broke")
    }

    fn review(
        &self,
        key: &str,
        job: &Job,
        cancel: &Cancel,
        on_stage: &dyn Fn(&str),
    ) -> Result<Report, Failure> {
        on_stage("find");
        lock(&self.reviews).push((key.into(), job.clone()));
        while self.long_review.load(SeqCst) {
            if cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(100));
                self.stopped_reviews.fetch_add(1, SeqCst);
                return Err(Failure::Stopped);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let found = lock(&self.reviewed).pop_front();
        Ok(Report {
            repo: job.repo.clone(),
            from: job.from.clone(),
            to: job.to.clone(),
            findings: found.unwrap_or_else(|| Ok(Vec::new()))?,
            ..Report::default()
        })
    }

    fn command(&self, key: &str, task: &Task, cancel: &Cancel) -> Result<CommandRun, Broken> {
        lock(&self.commands).push((key.into(), task.clone()));
        while self.long_command.load(SeqCst) {
            if cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(100));
                self.stopped_commands.fetch_add(1, SeqCst);
                return Err(Broken::Stopped);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(file) = &*lock(&self.leaves) {
            std::fs::write(task.tree.join(file), "x").unwrap();
        }
        Ok(CommandRun::none(&task.repo, CommandOutcome::Passed))
    }

    fn changed(&self, _key: &str) {}

    fn notify(&self, issue: &Issue, news: News, step: &str) {
        lock(&self.news).push((issue.key.clone(), news, step.into()));
    }

    fn now(&self) -> i64 {
        assert!(!self.crash.load(SeqCst), "the clock broke");
        self.clock.load(SeqCst)
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    world: Arc<Fake>,
    pipes: Arc<Pipelines>,
}

fn issue(key: &str, priority: Option<&str>) -> Issue {
    Issue {
        key: key.into(),
        summary: format!("Do {key}"),
        status_category: "new".into(),
        priority: priority.map(String::from),
        ..Issue::default()
    }
}

impl Fixture {
    /// Not started up yet.
    fn new() -> Fixture {
        Fixture::with_tick(TICK)
    }

    fn with_tick(tick: Duration) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let store = RunStore::new(tmp.path().join("pipeline"));
        let pipes = Pipelines::with_tick(store, tick);
        let world = Arc::new(Fake::default());
        *lock(&world.pipes) = Arc::downgrade(&pipes);
        world.clock.store(1000, SeqCst);
        Fixture { tmp, world, pipes }
    }

    fn started() -> Fixture {
        let f = Fixture::new();
        f.pipes.startup(f.world.clone());
        f
    }

    /// Quits, and starts over the same files.
    fn restart(&mut self) {
        self.pipes.shutdown();
        lock(&self.world.turns).clear();
        self.pipes = Pipelines::new(RunStore::new(self.tmp.path().join("pipeline")));
        *lock(&self.world.pipes) = Arc::downgrade(&self.pipes);
        self.pipes.startup(self.world.clone());
        self.settle();
    }

    /// Until all that was posted, and what it led to, is done. The worker
    /// takes one message at a time and starts at most one step after each,
    /// so every answer here means that one more was started.
    fn settle(&self) {
        for _ in 0..12 {
            self.pipes.ask("nobody", Event::Tick).unwrap_err();
        }
    }

    fn analysed(&self, key: &str) {
        lock(&self.world.analyses).insert(key.into(), 5);
    }

    /// Its first message is sent.
    fn start(&self, key: &str) -> String {
        self.analysed(key);
        self.pipes.prepare(&issue(key, None)).unwrap();
        self.settle();
        self.chat(key, "solution")
    }

    /// The same, of a task handed over.
    fn start_handed(&self, key: &str) -> String {
        self.analysed(key);
        self.pipes.hand_over(&issue(key, None), false).unwrap();
        self.settle();
        self.chat(key, "solution")
    }

    /// What is done beside the worker has come to this.
    #[track_caller]
    fn until(&self, key: &str, wanted: impl Fn(&Run) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !wanted(&self.pipes.run(key).unwrap()) {
            assert!(Instant::now() < end, "{:?}", self.pipes.run(key));
            std::thread::sleep(Duration::from_millis(2));
        }
        self.settle();
    }

    fn start_waiting(&self, key: &str) {
        self.analysed(key);
        self.pipes.prepare(&issue(key, None)).unwrap();
        self.settle();
        self.is(key, "solution", Waiting, None);
    }

    /// Its Implementer is in the first turn.
    fn code(&self, key: &str, place: &Path) -> String {
        let chat = self.start(key);
        self.end(&chat, SOLUTION);
        self.approve(key, place);
        self.chat(key, "code")
    }

    fn approve(&self, key: &str, place: &Path) {
        self.ask_approval(key, place);
        self.settle();
    }

    fn ask_approval(&self, key: &str, place: &Path) {
        let start = crate::git::line(place, &["rev-parse", "HEAD"]);
        self.ask_approval_from(key, place, start.as_deref().unwrap_or("abc"));
    }

    fn ask_approval_from(&self, key: &str, place: &Path, start: &str) {
        let places = vec![Place {
            repo: "api".into(),
            path: place.into(),
            start: start.into(),
        }];
        let version = self.pipes.run(key).unwrap().solution_version;
        let approved = Event::Approved {
            version,
            places,
            picks: Vec::new(),
        };
        self.pipes.ask(key, approved).unwrap();
    }

    fn end(&self, chat: &str, text: &str) {
        self.world.end_turn(chat, text, false);
        self.settle();
    }

    fn step(&self, key: &str, step: &str) -> StepRun {
        self.pipes.run(key).unwrap().steps[step].clone()
    }

    fn chat(&self, key: &str, step: &str) -> String {
        self.step(key, step).chat.unwrap()
    }

    #[track_caller]
    fn is(&self, key: &str, step: &str, state: PipeState, why: Option<Why>) {
        let s = self.step(key, step);
        assert_eq!((s.state, s.why), (state, why), "{key} {step}");
    }

    fn tick(&self) {
        self.pipes.tell(Message::Tick);
        self.settle();
    }

    fn sent(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *lock(&self.world.sends))
    }

    fn news(&self) -> Vec<(String, News, String)> {
        std::mem::take(&mut *lock(&self.world.news))
    }

    fn started_chats(&self) -> Vec<String> {
        let starts = lock(&self.world.starts);
        starts.iter().map(|(chat, _)| chat.clone()).collect()
    }

    fn saved(&self, key: &str) -> Run {
        let store = RunStore::new(self.tmp.path().join("pipeline"));
        let mut runs = store.load_all().into_iter();
        runs.find(|(k, _)| k == key).unwrap().1.unwrap()
    }
}

/// The next call waits: what tells that it began, and lets it go on.
fn hold(slot: &Mutex<Option<Hold>>) -> (Receiver<()>, Sender<()>) {
    let (began, has_begun) = mpsc::channel();
    let (go, may_go) = mpsc::channel();
    *lock(slot) = Some((began, may_go));
    (has_begun, go)
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.pipes.shutdown();
    }
}

fn repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "master"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
}

fn told(key: &str, news: News, step: &str) -> (String, News, String) {
    (key.into(), news, step.into())
}

fn failed(message: &str) -> Option<Why> {
    let message = message.into();
    Some(Why::Failed { message })
}

#[test]
fn from_analysis_to_ready() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    f.analysed("K-1");
    f.pipes.observe(&[issue("K-1", None)]);
    f.pipes.analysis_done("K-1");
    f.settle();
    let chat = f.chat("K-1", "solution");
    assert_eq!(*lock(&f.world.starts), [(chat.clone(), Access::Read)]);
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, chat);
    for part in ["K-1: Do K-1", "Propose a solution.", "/a/K-1.md"] {
        assert!(sent[0].1.contains(part), "{}", sent[0].1);
    }
    f.end(&chat, SOLUTION);
    // Nobody has asked for it yet.
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(f.news(), []);
    f.approve("K-1", &api);
    let code = f.chat("K-1", "code");
    assert_ne!(code, chat);
    assert_eq!(lock(&f.world.starts)[1], (code.clone(), Access::Edit));
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains(&api.display().to_string()));
    f.end(&code, CODE);
    assert_eq!(f.news(), [told("K-1", News::Ready, "ready")]);
    let run = f.pipes.run("K-1").unwrap();
    assert!(run.is_ready() && !run.seen);
    f.pipes.seen("K-1");
    f.settle();
    assert!(f.pipes.run("K-1").unwrap().seen);
    assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
    assert_eq!(f.sent(), []);
}

#[test]
fn the_tests_are_checked_on_what_is_committed() {
    let f = Fixture::started();
    *lock(&f.world.scheme) = Some(Scheme::without_review());
    let api = f.tmp.path().join("api");
    repo(&api);
    let commit = || git(&api, &["commit", "-q", "--allow-empty", "-m", "more"]);
    let head = || git(&api, &["rev-parse", "HEAD"]).trim().to_string();
    let commits = || f.pipes.run("K-1").unwrap().commits["api"].clone();
    let chat = f.start("K-1");
    f.end(&chat, SOLUTION);
    f.approve("K-1", &api);
    // Side by side, in one task.
    let (plan, code) = (f.chat("K-1", "test-plan"), f.chat("K-1", "code"));
    assert!(lock(&f.world.starts).contains(&(plan.clone(), Access::Read)));
    f.sent();
    let points = r#"{"points": [{"repo": "api", "check": "Empty is refused"}]}"#;
    f.end(&plan, &format!("```jirmux-result\n{points}\n```"));
    let sent = f.sent();
    assert_eq!((sent.len(), &sent[0].0), (1, &code));
    assert!(sent[0].1.contains("Empty is refused"));
    commit();
    f.end(&code, CODE);
    assert_eq!(commits(), head());
    let check = f.chat("K-1", "test-check");
    assert!(lock(&f.world.starts).contains(&(check.clone(), Access::Commands)));

    let verdict = r#"{"points": [{"id": 1, "verdict": "passed", "test": "TestEmpty"}]}"#;
    let ends = || {
        let mut end = TurnEnd::saying(&check, &format!("```jirmux-result\n{verdict}\n```"));
        end.answers[0].ran = vec![Ran {
            command: format!("cd {} && go test ./...", api.display()),
            ok: true,
        }];
        f.world.end_with(end);
        f.settle();
    };
    // The user commits while the tests run.
    commit();
    ends();
    f.is(
        "K-1",
        "test-check",
        NeedsYou,
        failed("New commits came while it worked, in: api"),
    );
    // And once more before they are run again.
    commit();
    let step = "test-check".to_string();
    f.pipes.ask("K-1", Event::Retry { step }).unwrap();
    f.settle();
    assert_eq!(commits(), head());
    ends();
    assert!(f.pipes.run("K-1").unwrap().is_ready());
    assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
}

const RESEARCH: &str = "```jirmux-result\n{\"text\": \"Now\", \"summary\": \"S\"}\n```";

fn analytics(key: &str) -> Issue {
    Issue {
        kind: TaskKind::Analytics,
        ..issue(key, None)
    }
}

#[test]
fn an_analytics_task_ends_in_its_research() {
    let f = Fixture::started();
    f.analysed("K-1");
    f.pipes.observe(&[analytics("K-1")]);
    f.pipes.analysis_done("K-1");
    f.settle();
    f.is("K-1", "research", Working, None);
    let chat = f.chat("K-1", "research");
    f.world.begin_turn(&chat);
    f.world.end_turn(&chat, RESEARCH, false);
    f.settle();
    let version = f.pipes.run("K-1").unwrap().solution_version;
    let accept = Event::ResearchAccepted { version };
    f.pipes.ask("K-1", accept).unwrap();
    assert!(f.pipes.run("K-1").unwrap().is_ready());
    // Nothing was built on it.
    f.pipes.start_over(&analytics("K-1")).unwrap();
    f.settle();
    f.is("K-1", "research", Working, None);
    let run = f.pipes.run("K-1").unwrap();
    assert!(run.factory.is_some() && run.solution_version == version);
}

#[test]
fn a_prepared_solution_of_an_analytics_task_gives_way() {
    let f = Fixture::started();
    let old = f.start("K-1");
    f.world.begin_turn(&old);
    f.world.end_turn(&old, SOLUTION, false);
    f.settle();
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    // The board on the screen may be newer than the one seen last.
    f.pipes.hand_over(&analytics("K-1"), false).unwrap();
    f.settle();
    f.is("K-1", "research", Working, None);
    let run = f.pipes.run("K-1").unwrap();
    assert!(run.factory.is_some() && run.research_step().is_some());
    assert_eq!(run.issue.kind, TaskKind::Analytics);
    // Once it is the right one, a click only hands it over.
    let chat = f.chat("K-1", "research");
    f.pipes.hand_over(&analytics("K-1"), false).unwrap();
    f.settle();
    assert_eq!(f.chat("K-1", "research"), chat);
}

#[test]
fn nothing_starts_by_itself_when_off_done_or_unknown() {
    let f = Fixture::started();
    let done = Issue {
        status_category: "done".into(),
        ..issue("K-2", None)
    };
    for key in ["K-1", "K-2", "K-3"] {
        f.analysed(key);
    }
    // No board was seen yet.
    f.pipes.analysis_done("K-1");
    f.settle();
    f.pipes.observe(&[issue("K-1", None), done]);
    lock(&f.world.config).auto = false;
    f.pipes.analysis_done("K-1");
    f.settle();
    lock(&f.world.config).auto = true;
    for key in ["K-2", "K-3"] {
        f.pipes.analysis_done(key);
    }
    f.settle();
    assert_eq!(f.pipes.all(), []);
    f.pipes.analysis_done("K-1");
    f.settle();
    f.is("K-1", "solution", Working, None);
}

#[test]
fn limits_and_priority() {
    let f = Fixture::started();
    lock(&f.world.config).architects = 1;
    let first = f.start("K-0");
    for (key, priority) in [("K-1", Some("Low")), ("K-2", Some("High")), ("K-3", None)] {
        f.analysed(key);
        f.pipes.prepare(&issue(key, priority)).unwrap();
    }
    f.settle();
    assert_eq!(f.started_chats(), ["K-0-solution-0"]);
    // One that waits for the user takes no place, whatever it waits for.
    f.end(&first, SOLUTION);
    f.end("K-2-solution-1", QUESTION);
    f.end("K-3-solution-2", SOLUTION);
    let order = ["K-0", "K-2", "K-3", "K-1"].into_iter().enumerate();
    let order: Vec<_> = order.map(|(i, k)| format!("{k}-solution-{i}")).collect();
    assert_eq!(f.started_chats(), order);
    // The user's answer is never refused, but takes the place.
    f.world.begin_turn("K-2-solution-1");
    f.settle();
    f.is("K-2", "solution", Working, None);
    f.end("K-1-solution-3", SOLUTION);
    f.start_waiting("K-4");
    f.end("K-2-solution-1", SOLUTION);
    f.is("K-4", "solution", Working, None);
}

#[test]
fn those_past_the_approval_have_their_own_limit() {
    let f = Fixture::started();
    *lock(&f.world.config) = PipelineConfig {
        tasks: 1,
        architects: 1,
        ..PipelineConfig::default()
    };
    let place = f.tmp.path();
    let code = f.code("K-1", place);
    let second = f.start("K-2");
    f.end(&second, SOLUTION);
    f.approve("K-2", place);
    f.is("K-2", "code", Waiting, None);
    f.end(&code, NEEDS);
    f.is("K-2", "code", Working, None);
}

#[test]
fn a_task_takes_one_place_for_all_its_steps() {
    let f = Fixture::started();
    lock(&f.world.config).tasks = 1;
    let mut scheme = Scheme::plain();
    for id in ["check", "check2"] {
        let mut step = scheme.step("solution").unwrap().clone();
        (step.id, step.after) = (id.into(), vec!["code".into()]);
        if let PipeKind::Agent { result, .. } = &mut step.kind {
            *result = ResultKind::Text;
        }
        scheme.steps.push(step);
    }
    let ready = scheme.steps.iter_mut().find(|s| s.id == "ready").unwrap();
    ready.after = vec!["check".into(), "check2".into()];
    *lock(&f.world.scheme) = Some(scheme);
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = f.code("K-1", &api);
    f.end(&code, CODE);
    f.is("K-1", "check", Working, None);
    f.is("K-1", "check2", Working, None);
    f.news();
    // The news is about the step that made it.
    for id in ["check", "check2"] {
        f.end(&f.chat("K-1", id), QUESTION);
        assert_eq!(f.news(), [told("K-1", News::NeedsYou, id)]);
    }
}

#[test]
fn of_equal_ones_the_first_goes_first() {
    let f = Fixture::started();
    lock(&f.world.config).architects = 1;
    let first = f.start("K-0");
    for (key, at) in [("K-2", 2000), ("K-1", 3000)] {
        f.world.clock.store(at, SeqCst);
        f.start_waiting(key);
    }
    f.end(&first, SOLUTION);
    f.is("K-2", "solution", Working, None);
    f.is("K-1", "solution", Waiting, None);
}

#[test]
fn a_usage_limit_holds_everyone_until_it_resets() {
    let f = Fixture::started();
    lock(&f.world.fails).insert("K-1".into(), "limit");
    f.start("K-1");
    let until = 1000 + 1800;
    let why = Some(Why::Limit { until, of: None });
    f.is("K-1", "solution", Interrupted, why.clone());
    f.start_waiting("K-2");
    lock(&f.world.fails).clear();
    f.world.clock.store(until - 1, SeqCst);
    f.tick();
    f.is("K-1", "solution", Interrupted, why);
    f.is("K-2", "solution", Waiting, None);
    f.world.clock.store(until, SeqCst);
    f.tick();
    f.is("K-1", "solution", Working, None);
    f.is("K-2", "solution", Working, None);
}

#[test]
fn a_limit_of_one_model_holds_only_its_step() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    let error = ChatError {
        resets_at: Some(5000),
        limit: Some("seven_day_opus".into()),
        ..ChatError::new("limit", "it limit")
    };
    f.world.over(&chat, "", Some(error), false);
    f.settle();
    let why = Some(Why::Limit {
        until: 5000,
        of: Some("seven_day_opus".into()),
    });
    f.is("K-1", "solution", Interrupted, why.clone());
    f.start("K-2");
    f.is("K-2", "solution", Working, None);
    f.tick();
    f.is("K-1", "solution", Interrupted, why);
    f.world.clock.store(5000, SeqCst);
    f.tick();
    f.is("K-1", "solution", Working, None);
}

#[test]
fn uncommitted_changes_are_sent_back() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = f.code("K-1", &api);
    f.sent();
    std::fs::write(api.join("new.txt"), "x").unwrap();
    f.end(&code, CODE);
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains("uncommitted changes in: api"));
    f.is("K-1", "code", Working, None);
    // What cannot be read is not clean.
    std::fs::remove_dir_all(api.join(".git")).unwrap();
    f.end(&code, CODE);
    let s = f.step("K-1", "code");
    assert_eq!(s.state, NeedsYou);
    let Some(Why::Failed { message }) = s.why else {
        panic!("{:?}", s.why);
    };
    assert!(message.starts_with("api: "), "{message}");
}

/// Handed over, and the Implementer is in the first turn, in the worktree
/// `api` that started from `start`.
fn handed_code(f: &Fixture, api: &Path, start: &str) -> String {
    f.may_make_from(api, start);
    let chat = f.start_handed("K-1");
    f.end(&chat, SOLUTION);
    f.until("K-1", |run| run.steps["code"].state == Working);
    f.chat("K-1", "code")
}

#[test]
fn the_changes_are_read_from_the_start_of_the_worktree() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let commit = |file: &str| {
        let path = api.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
        git(&api, &["add", "."]);
        git(&api, &["commit", "-q", "-m", file]);
    };
    // The user's settings change nothing.
    git(&api, &["config", "diff.noprefix", "true"]);
    git(&api, &["config", "diff.external", "false"]);
    git(&api, &["config", "color.diff", "always"]);
    commit("migrations/old.sql");
    let start = git(&api, &["rev-parse", "HEAD"]);
    let code = handed_code(&f, &api, start.trim());
    commit("migrations/новая.sql");
    commit("a.go");
    f.end(&code, CODE);
    let Some(Why::StoredData { files }) = f.step("K-1", "code").why else {
        panic!("{:?}", f.step("K-1", "code"));
    };
    let files: Vec<_> = files.into_iter().map(|t| (t.repo, t.file)).collect();
    assert_eq!(files, [("api".into(), "migrations/новая.sql".into())]);
}

#[test]
fn a_diff_that_cannot_be_read_needs_the_user() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = handed_code(&f, &api, &"1".repeat(40));
    f.end(&code, CODE);
    let s = f.step("K-1", "code");
    let Some(Why::Failed { message }) = s.why else {
        panic!("{:?}", s.why);
    };
    assert!(message.starts_with("api: "), "{message}");
}

#[test]
fn new_files_count_whatever_the_user_set() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    git(&api, &["config", "status.showUntrackedFiles", "no"]);
    let code = f.code("K-1", &api);
    std::fs::write(api.join("new.txt"), "x").unwrap();
    f.end(&code, CODE);
    f.is("K-1", "code", Working, None);
}

#[test]
fn the_worker_ticks_by_itself() {
    let f = Fixture::with_tick(Duration::from_millis(1));
    f.pipes.startup(f.world.clone());
    lock(&f.world.fails).insert("K-1".into(), "limit");
    f.start("K-1");
    lock(&f.world.fails).clear();
    let (began, go) = hold(&f.world.hold);
    f.world.clock.store(1000 + 1800, SeqCst);
    // Nothing is posted: only a tick can have it sent again.
    began.recv_timeout(Duration::from_secs(10)).unwrap();
    go.send(()).unwrap();
    f.settle();
    f.is("K-1", "solution", Working, None);
}

#[test]
fn a_restart_resumes() {
    let mut f = Fixture::started();
    f.code("K-1", &f.tmp.path().join("api"));
    let chat = f.start("K-2");
    f.end(&chat, QUESTION);
    f.world.begin_turn(&chat);
    f.settle();
    let first = f.start("K-3");
    f.sent();
    let started = f.started_chats();
    f.restart();
    f.is("K-1", "solution", Done, None);
    f.is("K-1", "code", Interrupted, Some(Why::Restarted));
    let mut sent = f.sent();
    sent.sort();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], (chat, prompts::go_on()));
    // Its task may not have been read.
    assert_eq!(sent[1].0, first);
    assert!(sent[1].1.contains("Propose a solution."));
    assert_eq!(f.started_chats(), started);
}

#[test]
fn a_deleted_chat_can_be_replaced() {
    let f = Fixture::started();
    let chat = f.start_handed("K-1");
    f.end(&chat, QUESTION);
    f.sent();
    f.news();
    let retry = || Event::Retry {
        step: "solution".into(),
    };
    lock(&f.world.fails).insert("K-1".into(), "gone");
    f.pipes.ask("K-1", retry()).unwrap();
    f.settle();
    f.is("K-1", "solution", NeedsYou, Some(Why::ChatDeleted));
    // Nobody has deleted it here.
    assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
    lock(&f.world.fails).clear();
    f.sent();
    f.pipes.ask("K-1", retry()).unwrap();
    f.settle();
    let new = f.chat("K-1", "solution");
    assert_ne!(new, chat);
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, new);
    assert!(sent[0].1.contains("Propose a solution."));
}

#[test]
fn a_message_that_cannot_be_sent_does_not_hang_the_step() {
    for code in ["error", "panic"] {
        let f = Fixture::started();
        lock(&f.world.fails).insert("K-1".into(), code);
        f.start_handed("K-1");
        f.start("K-2");
        // Tried twice, in the same chat.
        assert_eq!(f.started_chats(), ["K-1-solution-0", "K-2-solution-1"]);
        let why = match code {
            "panic" => "Internal error: send",
            _ => "it error",
        };
        f.is("K-1", "solution", NeedsYou, failed(why));
        f.is("K-2", "solution", Working, None);
        assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
    }
}

#[test]
fn a_process_that_dies_in_a_turn_ends_it_once() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, QUESTION);
    f.world.begin_turn(&chat);
    f.settle();
    f.sent();
    f.news();
    // The new analysis is told in the turn.
    lock(&f.world.fails).insert("K-1".into(), "died");
    lock(&f.world.analyses).insert("K-1".into(), 6);
    let (began, go) = hold(&f.world.hold);
    f.pipes.analysis_done("K-1");
    began.recv().unwrap();
    // The send that follows the end is held too: it goes well.
    let (again, go_again) = hold(&f.world.hold);
    go.send(()).unwrap();
    again.recv().unwrap();
    lock(&f.world.fails).clear();
    go_again.send(()).unwrap();
    f.settle();
    f.is("K-1", "solution", Working, None);
    let sent = f.sent();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].1.contains(&prompts::analysis_redone(false)));
    assert_eq!(f.news(), []);
}

/// A turn has ended, but its chat is at work for an agent in the background.
#[test]
fn a_message_lost_after_a_turn_does_not_hang_the_step() {
    for (lost, state, why) in [(1, Working, None), (2, NeedsYou, failed("it died"))] {
        let f = Fixture::started();
        let chat = f.start("K-1");
        f.sent();
        f.world.lost.store(lost, SeqCst);
        f.end(&chat, "```jirmux-result\n{\n```");
        f.is("K-1", "solution", state, why);
        let sent = f.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].1.starts_with(&sent[0].1));
    }
}

/// The process has stopped reading, but its answer still arrives.
#[test]
fn a_message_lost_before_a_good_end_is_told_after_it() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, QUESTION);
    f.world.begin_turn(&chat);
    f.settle();
    f.sent();
    f.world.lost.store(1, SeqCst);
    lock(&f.world.analyses).insert("K-1".into(), 6);
    f.pipes.analysis_done("K-1");
    f.settle();
    let told = (chat.clone(), prompts::analysis_redone(false));
    assert_eq!(f.sent(), std::slice::from_ref(&told));
    f.end(&chat, SOLUTION);
    assert_eq!(f.sent(), [told]);
    f.is("K-1", "solution", Working, None);
}

#[test]
fn a_chat_that_cannot_be_made_is_told() {
    let f = Fixture::started();
    f.world.no_chats.store(true, SeqCst);
    f.analysed("K-1");
    f.pipes.prepare(&issue("K-1", None)).unwrap();
    f.settle();
    f.is("K-1", "solution", NeedsYou, failed("No chats today"));
    assert_eq!(f.sent(), []);
}

#[test]
fn what_a_chat_does_while_it_is_made_is_not_lost() {
    let f = Fixture::started();
    f.world.eager.store(true, SeqCst);
    f.start("K-1");
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
}

#[test]
fn a_step_gets_no_more_access_than_the_run_gives_it() {
    let f = Fixture::started();
    let mut scheme = Scheme::plain();
    let step = scheme.steps.iter_mut().find(|s| s.id == "solution");
    if let PipeKind::Agent { agent, access, .. } = &mut step.unwrap().kind {
        *agent = "implementer".into();
        *access = Some(Access::Read);
    }
    *lock(&f.world.scheme) = Some(scheme);
    f.start("K-1");
    assert_eq!(lock(&f.world.starts)[0].1, Access::Read);
}

#[test]
fn one_ready_before_the_inbox_stays_there_when_it_is_shown() {
    let mut f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = f.code("K-1", &api);
    f.end(&code, CODE);
    f.pipes.shutdown();
    let file = f.tmp.path().join("pipeline/K-1/run.json");
    let before_the_inbox = |seen: bool| {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(old.as_object_mut().unwrap().remove("filed").is_some());
        old["seen"] = seen.into();
        std::fs::write(&file, old.to_string()).unwrap();
    };
    before_the_inbox(false);
    f.restart();
    for _ in 0..2 {
        f.pipes.seen("K-1");
        f.settle();
        let run = f.pipes.run("K-1").unwrap();
        assert_eq!((run.seen, run.filed), (true, Some(false)));
    }
    // One that was looked at does not come back.
    f.pipes.shutdown();
    before_the_inbox(true);
    f.restart();
    assert_eq!(f.pipes.run("K-1").unwrap().filed, Some(true));
}

#[test]
fn a_broken_run_is_told_and_the_rest_goes_on() {
    let mut f = Fixture::started();
    f.start("K-1");
    f.start("K-2");
    f.pipes.shutdown();
    let dir = f.tmp.path().join("pipeline/K-1");
    std::fs::write(dir.join("run.json"), "{").unwrap();
    f.restart();
    assert!(f.pipes.error("K-1").unwrap().contains("run.json"));
    assert_eq!(f.pipes.error("K-2"), None);
    f.is("K-2", "solution", Working, None);
    // Not by itself: the user may want to repair it.
    f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
    f.pipes.analysis_done("K-1");
    f.settle();
    assert_eq!(f.pipes.run("K-1"), None);
    // Nor by a hand-over, which may be a click on a card that does not tell it.
    let error = f.pipes.hand_over(&issue("K-1", None), false).unwrap_err();
    assert!(error.contains("cannot be read"), "{error}");
    assert!(dir.join("run.json").exists());
    f.pipes.hand_over(&issue("K-1", None), true).unwrap();
    f.settle();
    assert!(f.pipes.run("K-1").unwrap().factory.is_some());
    assert_eq!(f.pipes.error("K-1"), None);
    let bad = std::fs::read_to_string(dir.join("run.bad")).unwrap();
    assert_eq!(bad, "{");
    assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
}

#[test]
fn a_closed_pipeline_is_over_until_the_user_starts_another() {
    let mut f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = f.code("K-1", &api);
    let architect = f.chat("K-1", "solution");
    let other = f.start("K-2");
    f.news();
    f.sent();
    f.pipes.close("K-1").unwrap();
    // Also one between turns may have left something running.
    let stops = std::mem::take(&mut *lock(&f.world.stops));
    assert!(stops.contains(&code) && stops.contains(&architect));
    assert!(!stops.contains(&other));
    let gone = |f: &Fixture| {
        f.settle();
        assert_eq!(f.pipes.run("K-1"), None);
        assert_eq!(f.pipes.error("K-1"), None);
    };
    gone(&f);
    // The user need not be told of what Close has stopped.
    assert_eq!(*lock(&f.world.unheard), []);
    // What comes late is nobody's: only the chat itself tells of it.
    f.world.begin_turn(&code);
    f.world.end_turn(&code, CODE, false);
    f.world.begin_turn(&code);
    let died = ChatError::new("died", "it died");
    f.world.over(&code, "", Some(died), false);
    f.pipes.post("K-1", Event::Continue);
    gone(&f);
    let ends = [(code.clone(), false), (code.clone(), true)];
    assert_eq!(*lock(&f.world.unheard), ends);
    let dir = f.tmp.path().join("pipeline/K-1");
    assert!(!dir.join("run.json").exists() && dir.join("run.closed").exists());
    assert!(f.sent().is_empty() && f.news().is_empty());
    assert!(f.pipes.close("K-1").is_err());

    // Nor does it start by itself, now or after a restart.
    let again = |f: &Fixture| {
        f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
        f.pipes.analysis_done("K-1");
        gone(f);
    };
    again(&f);
    f.restart();
    again(&f);
    f.start("K-1");
    f.is("K-1", "solution", Working, None);
    f.is("K-2", "solution", Working, None);
    assert!(dir.join("run.closed").exists());
}

#[test]
fn a_ready_and_a_broken_pipeline_can_be_closed() {
    let mut f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let code = f.code("K-1", &api);
    f.end(&code, CODE);
    assert!(f.pipes.run("K-1").unwrap().is_ready());
    f.pipes.close("K-1").unwrap();
    assert_eq!(f.pipes.run("K-1"), None);

    f.start("K-2");
    f.pipes.shutdown();
    let dir = f.tmp.path().join("pipeline/K-2");
    std::fs::write(dir.join("run.json"), "{").unwrap();
    f.restart();
    assert!(f.pipes.error("K-2").is_some());
    f.pipes.close("K-2").unwrap();
    assert_eq!(f.pipes.error("K-2"), None);
    assert_eq!(
        std::fs::read_to_string(dir.join("run.closed")).unwrap(),
        "{"
    );
    assert!(f.pipes.close("K-3").is_err());
}

#[test]
fn one_whose_worktrees_are_being_made_is_not_closed() {
    let f = Fixture::started();
    f.start("K-1");
    let claim = f.pipes.claim("K-1", Doing::Making).unwrap();
    let e = f.pipes.close("K-1").unwrap_err();
    assert_eq!(e.code, "busy");
    assert!(e.message.contains("worktrees"), "{}", e.message);
    drop(claim);
    // Nor the other way round.
    let claim = f.pipes.claim("K-1", Doing::Closing).unwrap();
    let approved = f.pipes.approve("K-1", 1, &[], &[], None, &f.trees());
    for e in [f.pipes.close("K-1"), approved] {
        let e = e.unwrap_err();
        assert_eq!(e.message, "The factory is closing K-1");
    }
    drop(claim);
    f.pipes.close("K-1").unwrap();
}

#[test]
fn an_architect_in_the_queue_does_not_start_for_a_done_task() {
    let f = Fixture::started();
    lock(&f.world.config).architects = 1;
    let first = f.start("K-1");
    f.start_waiting("K-2");
    let done = Issue {
        status_category: "done".into(),
        ..issue("K-2", None)
    };
    f.pipes.observe(&[issue("K-1", None), done]);
    f.end(&first, QUESTION);
    f.is("K-2", "solution", Waiting, None);
    // It was opened again.
    f.pipes.observe(&[issue("K-1", None), issue("K-2", None)]);
    f.settle();
    f.is("K-2", "solution", Working, None);
}

#[test]
fn a_run_that_was_not_seen_is_not_overwritten() {
    let mut f = Fixture::started();
    f.start("K-1");
    let root = f.tmp.path().join("pipeline");
    let mode = |mode| std::fs::set_permissions(&root, Permissions::from_mode(mode)).unwrap();
    f.pipes.shutdown();
    let old = std::fs::read_to_string(root.join("K-1/run.json")).unwrap();
    mode(0o000);
    f.restart();
    f.pipes.observe(&[issue("K-1", None)]);
    f.pipes.analysis_done("K-1");
    f.settle();
    let start = || f.pipes.hand_over(&issue("K-1", None), true);
    let error = start().unwrap_err();
    mode(0o700);
    assert!(error.contains("aside"), "{error}");
    // Not by itself, as with a broken one.
    f.pipes.analysis_done("K-1");
    f.settle();
    assert_eq!(f.pipes.run("K-1"), None);
    start().unwrap();
    let bad = std::fs::read_to_string(root.join("K-1/run.bad")).unwrap();
    assert_eq!(bad, old);
}

#[test]
fn silence_is_told_once() {
    let f = Fixture::started();
    let chat = f.start_handed("K-1");
    let quiet_beside = |min: u64, beside_work: bool| {
        let time = Duration::from_secs(min * 60);
        lock(&f.world.quiet).insert(chat.clone(), Quiet { time, beside_work });
        f.tick();
        f.step("K-1", "solution").live.silent
    };
    let quiet = |min: u64| quiet_beside(min, false);
    let silent = [told("K-1", News::Silent, "solution")];
    assert!(!quiet(9));
    assert!(quiet(11));
    assert_eq!(f.news(), silent);
    assert!(quiet(12));
    assert_eq!(f.news(), []);
    // It spoke, and is silent again.
    assert!(!quiet(0));
    assert!(quiet(11));
    assert_eq!(f.news(), silent);
    // Commands in the background are given longer.
    assert!(!quiet_beside(29, true));
    assert_eq!(f.news(), []);
    assert!(quiet_beside(30, true));
    assert_eq!(f.news(), silent);
    f.is("K-1", "solution", Working, None);
    f.end(&chat, QUESTION);
    assert!(!f.step("K-1", "solution").live.silent);
    assert!(!quiet(13));
}

#[test]
fn background_work_counts_and_does_not_hang() {
    let f = Fixture::started();
    let chat = f.start_handed("K-1");
    f.world.end_with(TurnEnd {
        background: true,
        ..TurnEnd::saying(&chat, "I wait")
    });
    f.settle();
    f.is("K-1", "solution", Working, None);
    // It has its place in the limits.
    lock(&f.world.config).architects = 1;
    f.analysed("K-2");
    f.pipes.prepare(&issue("K-2", None)).unwrap();
    f.settle();
    f.is("K-2", "solution", Waiting, None);
    let quiet = Quiet {
        time: Duration::from_secs(660),
        beside_work: false,
    };
    lock(&f.world.quiet).insert(chat, quiet);
    f.tick();
    f.is("K-1", "solution", NeedsYou, Some(Why::Question));
    assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
}

#[test]
fn leaving_the_board_pauses() {
    let f = Fixture::started();
    f.start("K-1");
    f.start("K-2");
    let newer = Issue {
        summary: "Renamed".into(),
        ..issue("K-1", Some("High"))
    };
    let board = [newer.clone(), issue("K-2", None)];
    f.pipes.observe(&board);
    f.settle();
    assert_eq!(f.pipes.run("K-1").unwrap().issue, newer);
    assert_eq!(f.saved("K-1").issue, newer);
    let paused = |key: &str| f.pipes.run(key).unwrap().paused;
    assert!(!paused("K-1") && !paused("K-2"));
    f.pipes.observe(&board[..1]);
    f.settle();
    assert!(!paused("K-1") && paused("K-2"));
    // The user lets it go on: the next board does not pause it again.
    f.pipes.ask("K-2", Event::Continue).unwrap();
    f.pipes.observe(&board[..1]);
    f.settle();
    assert!(!paused("K-2"));
}

#[test]
fn a_quit_is_not_a_stop() {
    let mut f = Fixture::started();
    let code = f.code("K-1", &f.tmp.path().join("api"));
    let before = f.saved("K-1");
    f.pipes.shutdown();
    f.sent();
    f.world.end_turn(&code, "", true);
    assert_eq!(f.pipes.ask("K-1", Event::Stop), Err(QUITTING.into()));
    assert_eq!(f.saved("K-1"), before);
    assert_eq!(before.steps["code"].state, Working);
    assert_eq!(f.sent(), []);
    lock(&f.world.turns).insert(code);
    f.restart();
    f.is("K-1", "code", Interrupted, Some(Why::Restarted));
}

#[test]
fn a_quit_waits_for_what_is_being_done() {
    let f = Fixture::started();
    let (began, go) = hold(&f.world.hold);
    // It fails, and would be tried again.
    lock(&f.world.fails).insert("K-1".into(), "error");
    f.analysed("K-1");
    f.analysed("K-2");
    f.pipes.prepare(&issue("K-1", None)).unwrap();
    began.recv().unwrap();
    // The worker is busy: these wait behind the message.
    let pipes = f.pipes.clone();
    let asks = std::thread::spawn(move || pipes.prepare(&issue("K-2", None)));
    f.pipes.post("K-1", Event::Pause);
    let (pipes, world) = (f.pipes.clone(), f.world.clone());
    let quits = std::thread::spawn(move || {
        pipes.shutdown();
        world.let_go.load(SeqCst)
    });
    while !f.pipes.stopped() {
        std::thread::yield_now();
    }
    assert_eq!(asks.join().unwrap(), Err(QUITTING.into()));
    let before = f.saved("K-1");
    go.send(()).unwrap();
    assert!(quits.join().unwrap());
    // Until the worker is gone too.
    while Arc::strong_count(&f.pipes) > 1 {
        std::thread::yield_now();
    }
    assert_eq!(f.sent().len(), 1);
    assert_eq!(f.pipes.run("K-2"), None);
    assert_eq!(f.saved("K-1"), before);
    assert_eq!(before.steps["solution"].state, Working);
}

#[test]
fn a_quit_while_a_run_is_made_saves_nothing() {
    let f = Fixture::started();
    let (began, go) = hold(&f.world.hold_plan);
    f.analysed("K-1");
    let pipes = f.pipes.clone();
    let asks = std::thread::spawn(move || pipes.prepare(&issue("K-1", None)));
    began.recv().unwrap();
    let pipes = f.pipes.clone();
    let quits = std::thread::spawn(move || pipes.shutdown());
    while !f.pipes.stopped() {
        std::thread::yield_now();
    }
    go.send(()).unwrap();
    quits.join().unwrap();
    assert_eq!(asks.join().unwrap(), Err(QUITTING.into()));
    while Arc::strong_count(&f.pipes) > 1 {
        std::thread::yield_now();
    }
    assert_eq!(f.pipes.run("K-1"), None);
    assert!(!f.tmp.path().join("pipeline").exists());
}

#[test]
fn who_asks_never_hangs() {
    let f = Fixture::new();
    f.analysed("K-1");
    let start = || f.pipes.prepare(&issue("K-1", None));
    assert_eq!(start(), Err(NOT_STARTED.into()));
    let ask = |event| f.pipes.ask("K-1", event);
    assert_eq!(ask(Event::Pause), Err(NOT_STARTED.into()));
    // What needs no answer waits for the start.
    f.pipes.observe(&[issue("K-1", None)]);
    f.pipes.analysis_done("K-1");
    f.pipes.startup(f.world.clone());
    f.settle();
    f.is("K-1", "solution", Working, None);
    f.pipes.shutdown();
    assert_eq!(start(), Err(QUITTING.into()));
    assert_eq!(ask(Event::Pause), Err(QUITTING.into()));

    // The worker has died.
    let f = Fixture::new();
    lock(&f.pipes.gate).started = true;
    drop(lock(&f.pipes.inbox).take());
    let asked = f.pipes.ask("K-1", Event::Pause);
    assert_eq!(asked, Err(WORKER_FAILED.into()));
}

#[test]
fn a_panic_stays_with_its_task() {
    let f = Fixture::started();
    f.start("K-1");
    f.start("K-2");
    let before = f.pipes.run("K-1");
    f.world.crash.store(true, SeqCst);
    let error = f.pipes.ask("K-1", Event::Pause).unwrap_err();
    f.world.crash.store(false, SeqCst);
    assert!(error.contains("the clock broke"), "{error}");
    assert_eq!(f.pipes.error("K-1"), Some(error));
    assert_eq!(f.pipes.run("K-1"), before);
    f.pipes.ask("K-2", Event::Pause).unwrap();
    assert_eq!(f.pipes.error("K-2"), None);
    f.pipes.ask("K-1", Event::Pause).unwrap();
    assert_eq!(f.pipes.error("K-1"), None);
}

#[test]
fn a_run_that_cannot_be_saved_goes_on() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    let dir = f.tmp.path().join("pipeline/K-1");
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::write(&dir, "in the way").unwrap();
    f.end(&chat, SOLUTION);
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    let error = f.pipes.error("K-1").unwrap();
    assert!(
        error.starts_with("Cannot save the state of the task: "),
        "{error}"
    );
    std::fs::remove_file(&dir).unwrap();
    // An event that changes nothing.
    f.tick();
    assert_eq!(f.pipes.error("K-1"), None);
    assert_eq!(f.saved("K-1"), f.pipes.run("K-1").unwrap().at_rest());
}

#[test]
fn an_invalid_scheme_starts_nothing() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.analysed("K-2");
    *lock(&f.world.plan) = Some("no Ready step".into());
    let start = |key, again| {
        let issue = issue(key, None);
        if again {
            f.pipes.start_over(&issue)
        } else {
            f.pipes.prepare(&issue)
        }
    };
    assert_eq!(start("K-2", false), Err("no Ready step".into()));
    let before = f.pipes.run("K-1");
    assert_eq!(start("K-1", true), Err("no Ready step".into()));
    assert_eq!(f.pipes.run("K-1"), before);
    assert_eq!(f.pipes.run("K-2"), None);
    assert_eq!(*lock(&f.world.stops), Vec::<String>::new());
    f.end(&chat, SOLUTION);
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
}

#[test]
fn a_run_is_replaced_only_before_its_approval() {
    let f = Fixture::started();
    let old = f.start("K-1");
    let start = |key, again| {
        let issue = issue(key, None);
        if again {
            f.pipes.start_over(&issue)
        } else {
            f.pipes.prepare(&issue)
        }
    };
    assert!(start("K-1", false).unwrap_err().contains("already started"));
    assert!(start("K-2", false).unwrap_err().contains("analysed first"));
    assert!(start("../K-1", false).unwrap_err().contains("invalid name"));
    start("K-1", true).unwrap();
    f.settle();
    // The old chat is stopped, and what it does is not heard.
    assert_eq!(*lock(&f.world.stops), std::slice::from_ref(&old));
    let new = f.chat("K-1", "solution");
    assert_ne!(new, old);
    f.is("K-1", "solution", Working, None);
    f.end(&new, SOLUTION);
    f.approve("K-1", f.tmp.path());
    assert!(start("K-1", true).unwrap_err().contains("already approved"));
}

/// The repositories under one root, and the click on Approve.
impl Fixture {
    fn root(&self) -> PathBuf {
        self.tmp.path().join("root")
    }

    fn trees(&self) -> PathBuf {
        self.tmp.path().join("trees")
    }

    fn repo(&self, name: &str) -> PathBuf {
        let dir = self.root().join(name);
        repo(&dir);
        dir
    }

    /// What a user who agrees to everything sends.
    fn choices(&self, key: &str, repos: &[&str]) -> Vec<PlaceChoice> {
        let wanted: Vec<_> = repos.iter().map(|r| wanted(r)).collect();
        let cards = places::cards(&wanted, Some(&self.root()), key, &self.trees());
        let choice = |card: places::PlaceCard| {
            let (plan, tree) = match card.state {
                PlaceState::New { plan } => (Some(plan), None),
                PlaceState::There { mut trees } => (None, Some(trees.remove(0))),
                PlaceState::Problem { message } => panic!("{message}"),
            };
            PlaceChoice {
                repo: card.repo,
                plan,
                base: None,
                dir: tree.as_ref().map(|t| t.dir.clone()),
                branch: tree.map(|t| t.branch),
            }
        };
        cards.into_iter().map(choice).collect()
    }

    fn click(&self, key: &str, version: u32, choices: &[PlaceChoice]) -> Result<(), String> {
        let done = self.pipes.approve(
            key,
            version,
            choices,
            &[],
            Some(&self.root()),
            &self.trees(),
        );
        self.settle();
        done.map_err(|e| e.code)
    }

    fn add(&self, key: &str, choices: &[PlaceChoice]) -> Result<(), String> {
        let (root, trees) = (self.root(), self.trees());
        let done = self
            .pipes
            .add_repos(key, "code", choices, Some(&root), &trees);
        self.settle();
        done.map_err(|e| e.code)
    }

    /// At the approval of a solution that needs `api`.
    fn proposed(&self, key: &str) -> String {
        let chat = self.start(key);
        self.end(&chat, SOLUTION);
        self.sent();
        chat
    }
}

fn wanted(name: &str) -> WantedRepo {
    WantedRepo {
        name: name.into(),
        why: "why".into(),
    }
}

fn solution(text: &str, repos: &[&str]) -> String {
    let repos: Vec<_> = repos.iter().map(|r| wanted(r)).collect();
    let block = serde_json::json!({ "text": text, "repos": repos, "decisions": [] });
    format!("```jirmux-result\n{block}\n```")
}

/// Making a worktree of `repo` waits: until it does, and what lets it go on.
fn slow_checkout(repo: &Path) -> (impl Fn(), impl Fn()) {
    let hooks = repo.with_extension("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let (began, go) = (hooks.join("began"), hooks.join("go"));
    let body = format!(
        "touch '{}'; i=0; while [ ! -e '{}' ] && [ $i -lt 1500 ]; do sleep 0.02; i=$((i+1)); done",
        began.display(),
        go.display()
    );
    script(&hooks.join("post-checkout"), &body);
    git(repo, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let wait = move || {
        let end = Instant::now() + Duration::from_secs(20);
        while !began.exists() {
            assert!(Instant::now() < end, "no checkout");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    (wait, move || std::fs::write(&go, "").unwrap())
}

#[test]
fn two_approvals_make_one() {
    let f = Fixture::started();
    let api = f.repo("api");
    f.proposed("K-1");
    let choices = f.choices("K-1", &["api"]);
    let (wait, go) = slow_checkout(&api);
    std::thread::scope(|s| {
        let first = s.spawn(|| f.click("K-1", 1, &choices));
        wait();
        assert_eq!(f.click("K-1", 1, &choices), Err("busy".into()));
        assert_eq!(f.add("K-1", &[]), Err("busy".into()));
        // Neither the worker nor another task waits for git.
        f.start("K-2");
        f.is("K-2", "solution", Working, None);
        assert_eq!(f.click("K-2", 1, &[]), Err("plan_changed".into()));
        go();
        assert_eq!(first.join().unwrap(), Ok(()));
    });
    // One that comes later is refused too.
    assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
    let code = f.chat("K-1", "code");
    let sent = f.sent();
    let told: Vec<_> = sent.iter().filter(|(chat, _)| *chat == code).collect();
    assert_eq!(told.len(), 1);
    let tree = f.trees().join("K-1/api");
    assert!(told[0].1.contains(tree.to_str().unwrap()));
    let trees = worktree::task_repos(&f.trees().join("K-1"));
    assert_eq!(trees.len(), 1);
    let place = Place {
        repo: "api".into(),
        path: tree,
        start: git(&api, &["rev-parse", "HEAD"]),
    };
    assert_eq!(f.pipes.run("K-1").unwrap().places, [place]);
}

#[test]
fn what_cannot_be_approved_makes_nothing() {
    let f = Fixture::started();
    f.repo("api");
    let chat = f.start("K-1");
    let choices = f.choices("K-1", &["api"]);
    // Nothing is proposed yet.
    assert_eq!(f.click("K-1", 0, &choices), Err("plan_changed".into()));
    assert_eq!(f.add("K-1", &choices), Err("plan_changed".into()));
    f.end(&chat, SOLUTION);
    f.world.begin_turn(&chat);
    f.end(&chat, &solution("Two", &["api"]));
    assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
    // A decision that is not there.
    let pick = [Pick {
        decision: 1,
        option: 1,
    }];
    let (root, trees) = (f.root(), f.trees());
    let picked = f
        .pipes
        .approve("K-1", 2, &choices, &pick, Some(&root), &trees);
    assert_eq!(picked.unwrap_err().code, "error");
    // A choice that does not fit; the claim is not kept.
    assert_eq!(f.click("K-1", 2, &[]), Err("error".into()));
    assert_eq!(f.click("nobody", 1, &choices), Err("error".into()));
    assert!(!f.trees().exists());
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(f.click("K-1", 2, &choices), Ok(()));
    f.is("K-1", "code", Working, None);
    f.pipes.shutdown();
    let quit = f.pipes.approve("K-1", 2, &choices, &[], None, &f.trees());
    assert_eq!(quit.unwrap_err().message, QUITTING);
}

#[test]
fn a_solution_that_comes_while_git_works_is_not_approved() {
    let f = Fixture::started();
    let api = f.repo("api");
    let chat = f.proposed("K-1");
    let choices = f.choices("K-1", &["api"]);
    let (wait, go) = slow_checkout(&api);
    std::thread::scope(|s| {
        let first = s.spawn(|| f.click("K-1", 1, &choices));
        wait();
        f.world.begin_turn(&chat);
        f.end(&chat, &solution("Two", &["api"]));
        go();
        assert_eq!(first.join().unwrap(), Err("plan_changed".into()));
    });
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(f.pipes.run("K-1").unwrap().places, []);
    // What was made is used by the next one.
    let choices = f.choices("K-1", &["api"]);
    assert_eq!(choices[0].dir.as_deref(), Some("api"));
    assert_eq!(f.click("K-1", 2, &choices), Ok(()));
    f.is("K-1", "code", Working, None);
}

#[test]
fn a_run_made_anew_is_not_approved_by_an_old_card() {
    let f = Fixture::started();
    f.repo("api");
    f.proposed("K-1");
    let choices = f.choices("K-1", &["api"]);
    f.pipes.start_over(&issue("K-1", None)).unwrap();
    f.settle();
    f.end(&f.chat("K-1", "solution"), &solution("Two", &["api"]));
    assert_eq!(f.click("K-1", 1, &choices), Err("plan_changed".into()));
    assert_eq!(f.click("K-1", 2, &choices), Ok(()));
}

#[test]
fn what_was_approved_is_not_asked_again() {
    let f = Fixture::started();
    let api = f.repo("api");
    f.repo("web");
    f.repo("docs");
    let chat = f.proposed("K-1");
    assert_eq!(f.click("K-1", 1, &f.choices("K-1", &["api"])), Ok(()));
    let start = git(&api, &["rev-parse", "HEAD"]);
    // The Implementer has committed, and is in the middle of more.
    let tree = f.trees().join("K-1/api");
    git(&tree, &["commit", "-q", "--allow-empty", "-m", "work"]);
    std::fs::write(tree.join("new"), "x").unwrap();
    f.world.begin_turn(&chat);
    f.end(&chat, &solution("Two", &["api", "web"]));
    // The card was opened before `api` was approved.
    let both = f.choices("K-1", &["api", "web"]);
    assert_eq!(f.click("K-1", 2, &both), Err("plan_changed".into()));
    assert!(!f.trees().join("K-1/web").exists());
    assert_eq!(f.click("K-1", 2, &both[1..]), Ok(()));
    let run = f.pipes.run("K-1").unwrap();
    assert_eq!(run.approved.as_ref().unwrap().text, "Two");
    let names: Vec<_> = run.places.iter().map(|p| p.repo.as_str()).collect();
    assert_eq!(names, ["api", "web"]);
    assert_eq!(run.places[0].start, start);

    // One more, asked for together with one that is there.
    f.sent();
    let code = f.chat("K-1", "code");
    f.end(
        &code,
        "```jirmux-result\n{\"needs_repos\": [{\"name\": \"docs\"}, {\"name\": \"api\"}]}\n```",
    );
    assert_eq!(f.add("K-1", &[]), Err("error".into()));
    assert_eq!(f.add("K-1", &f.choices("K-1", &["docs"])), Ok(()));
    f.is("K-1", "code", Working, None);
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    for repo in ["docs", "api"] {
        let path = f.trees().join("K-1").join(repo);
        assert!(sent[0].1.contains(path.to_str().unwrap()), "{}", sent[0].1);
    }
    assert_eq!(f.pipes.run("K-1").unwrap().places[0].start, start);
    assert_eq!(f.add("K-1", &[]), Err("plan_changed".into()));
}

#[test]
fn a_panic_gives_the_claim_back() {
    let f = Fixture::new();
    let caught = caught(|| {
        let _claim = f.pipes.claim("K-1", Doing::Making).unwrap();
        assert_eq!(
            f.pipes.claim("K-1", Doing::Making).err().unwrap().code,
            "busy"
        );
        assert!(f.pipes.claim("K-2", Doing::Making).is_ok());
        panic!("git");
    });
    assert!(caught.is_err());
    assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
}

#[test]
fn a_new_analysis_is_told_to_the_architect() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, SOLUTION);
    f.sent();
    // Not newer.
    f.pipes.analysis_done("K-1");
    f.settle();
    assert_eq!(f.sent(), []);
    lock(&f.world.analyses).insert("K-1".into(), 6);
    f.pipes.analysis_done("K-1");
    f.settle();
    assert_eq!(f.sent(), [(chat, prompts::analysis_redone(false))]);
}

#[test]
fn go_on_waits_for_the_end_of_the_stopped_turn() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, QUESTION);
    f.world.begin_turn(&chat);
    f.settle();
    f.sent();
    f.world.slow_stop.store(true, SeqCst);
    f.pipes.ask("K-1", Event::Stop).unwrap();
    f.pipes.ask("K-1", Event::Continue).unwrap();
    f.settle();
    assert_eq!(*lock(&f.world.stops), std::slice::from_ref(&chat));
    assert_eq!(f.sent(), []);
    f.world.end_turn(&chat, "", true);
    f.settle();
    assert_eq!(f.sent(), [(chat, prompts::go_on())]);
}

/// The turn ends while the engine tells its chat something new.
#[test]
fn a_turn_that_ends_as_it_is_told_a_new_solution_does_not_make_it_ready() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    let chat = f.code("K-1", &api);
    let architect = f.chat("K-1", "solution");
    f.world.begin_turn(&architect);
    f.end(&architect, &SOLUTION.replace("One", "Two"));
    f.sent();
    let (began, go) = hold(&f.world.hold);
    f.ask_approval("K-1", &api);
    began.recv().unwrap();
    f.world.end_turn(&chat, CODE, false);
    go.send(()).unwrap();
    f.settle();
    assert_eq!(f.sent().len(), 1);
    f.is("K-1", "code", Working, None);
    f.is("K-1", "ready", Waiting, None);
    f.end(&chat, CODE);
    f.is("K-1", "ready", Done, None);
}

fn approved(run: &Run) -> bool {
    run.approved.is_some()
}

fn held(run: &Run) -> Option<super::Hold> {
    run.factory.as_ref()?.hold.clone()
}

impl Fixture {
    /// The worktree of `api` can be made.
    fn may_make(&self, path: &Path) {
        let start = crate::git::line(path, &["rev-parse", "HEAD"]);
        self.may_make_from(path, &start.unwrap_or_else(|| "abc".into()));
    }

    fn may_make_from(&self, path: &Path, start: &str) {
        let place = Place {
            repo: "api".into(),
            path: path.into(),
            start: start.into(),
        };
        *lock(&self.world.made) = Some(Ok(vec![place]));
    }
}

#[test]
fn a_task_handed_over_goes_to_ready_by_itself() {
    let f = Fixture::started();
    let api = f.tmp.path().join("api");
    repo(&api);
    f.may_make(&api);
    let chat = f.start_handed("K-1");
    f.end(&chat, SOLUTION);
    f.until("K-1", approved);
    f.end(&f.chat("K-1", "code"), CODE);
    assert!(f.pipes.run("K-1").unwrap().is_ready());
    assert_eq!(f.news(), [told("K-1", News::Ready, "ready")]);
    // The claim was given back.
    assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
}

#[test]
fn slow_worktrees_hold_up_nobody() {
    let f = Fixture::started();
    f.may_make(f.tmp.path());
    let chat = f.start_handed("K-1");
    let (began, go) = hold(&f.world.hold_places);
    f.end(&chat, SOLUTION);
    began.recv().unwrap();
    f.start("K-2");
    f.is("K-2", "solution", Working, None);
    f.is("K-1", "approval", Waiting, None);
    assert_eq!(f.pipes.close("K-1").unwrap_err().code, "busy");
    go.send(()).unwrap();
    f.until("K-1", approved);
}

#[test]
fn what_the_rule_refuses_is_the_users() {
    let mut f = Fixture::started();
    let there = super::Hold::Worktree {
        repo: Some("api".into()),
        message: "there".into(),
    };
    *lock(&f.world.made) = Some(Err(there.clone()));
    let chat = f.start_handed("K-1");
    f.end(&chat, SOLUTION);
    f.until("K-1", |run| held(run).is_some());
    assert_eq!(f.news(), [told("K-1", News::Approval, "approval")]);
    f.restart();
    assert_eq!(held(&f.pipes.run("K-1").unwrap()), Some(there));
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    assert_eq!(f.news(), []);
}

#[test]
fn a_panic_while_making_worktrees_is_told() {
    let f = Fixture::started();
    let chat = f.start_handed("K-1");
    f.end(&chat, SOLUTION);
    f.until("K-1", |run| held(run).is_some());
    let Some(super::Hold::Worktree { message, .. }) = held(&f.pipes.run("K-1").unwrap()) else {
        panic!("another hold");
    };
    assert!(message.contains("git broke"), "{message}");
    assert!(f.pipes.claim("K-1", Doing::Making).is_ok());
}

#[test]
fn worktrees_that_cannot_be_made_now_are_told() {
    let f = Fixture::started();
    let chat = f.start_handed("K-1");
    let claim = f.pipes.claim("K-1", Doing::Making).unwrap();
    f.end(&chat, SOLUTION);
    f.until("K-1", |run| held(run).is_some());
    drop(claim);
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
}

#[test]
fn a_quit_while_they_are_made_checks_again() {
    let mut f = Fixture::started();
    f.may_make(f.tmp.path());
    let chat = f.start_handed("K-1");
    let (began, go) = hold(&f.world.hold_places);
    f.end(&chat, SOLUTION);
    began.recv().unwrap();
    // Handed over with a check that nobody ends.
    let (again, go_again) = hold(&f.world.hold_places);
    f.restart();
    again.recv().unwrap();
    go.send(()).unwrap();
    f.is("K-1", "approval", Waiting, None);
    assert!(!approved(&f.pipes.run("K-1").unwrap()));
    go_again.send(()).unwrap();
    f.until("K-1", approved);
}

#[test]
fn starting_over_keeps_the_hand_over() {
    let f = Fixture::started();
    f.start("K-1");
    f.pipes.start_over(&issue("K-1", None)).unwrap();
    assert_eq!(f.pipes.run("K-1").unwrap().factory, None);
    f.pipes.hand_over(&issue("K-1", None), false).unwrap();
    // Of the analysis there is now, and with nothing held.
    lock(&f.world.analyses).insert("K-1".into(), 6);
    f.pipes.start_over(&issue("K-1", None)).unwrap();
    let handed = f.saved("K-1").factory.unwrap();
    assert_eq!((handed.analysis_at, handed.hold), (6, None));
}

#[test]
fn a_hand_over_starts_what_can_be_started() {
    let f = Fixture::started();
    let hand = |key| f.pipes.hand_over(&issue(key, None), false);
    assert_eq!(hand("K-1"), Err(NOT_ANALYSED.into()));
    assert_eq!(f.pipes.run("K-1"), None);
    // Nothing to approve in it.
    f.analysed("K-1");
    let mut scheme = Scheme::plain();
    let left = ["analysis", "solution", "ready"];
    scheme.steps.retain(|s| left.contains(&s.id.as_str()));
    scheme.steps[2].after = vec!["solution".into()];
    *lock(&f.world.scheme) = Some(scheme);
    // It writes no code, and calls the user as any other.
    hand("K-1").unwrap();
    f.settle();
    f.end(&f.chat("K-1", "solution"), QUESTION);
    assert_eq!(f.news(), [told("K-1", News::NeedsYou, "solution")]);
    *lock(&f.world.scheme) = None;
    f.analysed("K-2");
    hand("K-2").unwrap();
    hand("K-2").unwrap();
    assert!(f.saved("K-2").factory.is_some());
}

#[test]
fn a_task_not_handed_over_tells_nothing() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, QUESTION);
    f.is("K-1", "solution", NeedsYou, Some(Why::Question));
    f.world.begin_turn(&chat);
    f.end(&chat, SOLUTION);
    f.is("K-1", "approval", NeedsYou, Some(Why::Approval));
    lock(&f.world.fails).insert("K-2".into(), "error");
    f.start("K-2");
    f.is("K-2", "solution", NeedsYou, failed("it error"));
    assert_eq!(f.news(), []);
}

#[test]
fn priorities() {
    let rank = |p| priority_rank(Some(p));
    let ranks = [
        ("Blocker", 0),
        ("highest", 1),
        ("CRITICAL", 1),
        ("High", 2),
        ("Major", 2),
        ("Medium", 3),
        ("Normal", 3),
        ("Whatever", 3),
        ("Low", 4),
        ("Minor", 4),
        ("Lowest", 5),
        ("Trivial", 5),
    ];
    for (name, expected) in ranks {
        assert_eq!(rank(name), expected, "{name}");
    }
    assert_eq!(priority_rank(None), 3);
}

// ---- the review ----

impl Fixture {
    /// With a review after the code, and nothing else.
    fn reviewing() -> Fixture {
        let f = Fixture::started();
        *lock(&f.world.scheme) = Some(Scheme::without_tests());
        f
    }

    /// The code is done, with one more commit in the worktree that is returned.
    fn coded(&self, key: &str) -> PathBuf {
        let api = self.tmp.path().join(key);
        repo(&api);
        let start = head(&api);
        let chat = self.start(key);
        self.end(&chat, SOLUTION);
        self.ask_approval_from(key, &api, &start);
        self.settle();
        commit(&api);
        self.end(&self.chat(key, "code"), CODE);
        api
    }

    /// The user has the Implementer do something more.
    fn more_code(&self, key: &str) {
        let code = self.chat(key, "code");
        self.world.begin_turn(&code);
        self.end(&code, CODE);
    }

    fn wait(&self, what: &str, wanted: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !wanted() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.settle();
    }

    fn jobs(&self) -> Vec<(String, Job)> {
        lock(&self.world.reviews).clone()
    }

    fn begun(&self, n: usize) {
        self.wait("no review", || self.jobs().len() == n);
    }
}

fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"]).trim().into()
}

fn commit(repo: &Path) {
    git(repo, &["commit", "-q", "--allow-empty", "-m", "more"]);
}

#[test]
fn the_commits_are_reviewed_and_then_those_of_the_fix() {
    let f = Fixture::reviewing();
    let found = finding(Severity::Major, "It is lost");
    lock(&f.world.reviewed).push_back(Ok(vec![found]));
    let api = f.coded("K-1");
    let start = git(&api, &["rev-parse", "HEAD~1"]).trim().to_string();
    // What is found goes back by itself.
    f.until("K-1", |run| run.fixing.rounds == 1);
    let first = head(&api);
    let (_, job) = f.jobs().remove(0);
    assert_eq!((&job.from, &job.to, job.whole), (&start, &first, true));
    assert_eq!((job.repo.as_str(), &job.tree), ("api", &api));
    assert!(job.scope.contains(&format!("git diff {start} {first}")));
    assert!(job.goal.contains("One"), "{}", job.goal);

    commit(&api);
    let answer = r#"{"repos": [{"repo": "api", "done": "All"}], "answers": [{"finding": 1, "answer": "fixed"}]}"#;
    f.end(
        &f.chat("K-1", "code"),
        &format!("```jirmux-result\n{answer}\n```"),
    );
    f.until("K-1", Run::is_ready);
    let (_, job) = f.jobs().remove(1);
    assert_eq!(
        (&job.from, &job.to, job.whole),
        (&first, &head(&api), false)
    );
    assert!(job.scope.contains("R1") && job.scope.contains("It is lost"));
    assert_eq!(f.jobs().len(), 2);
}

#[test]
fn a_rewritten_history_is_reviewed_whole() {
    let f = Fixture::reviewing();
    let api = f.coded("K-1");
    let start = git(&api, &["rev-parse", "HEAD~1"]).trim().to_string();
    f.until("K-1", Run::is_ready);
    git(
        &api,
        &["commit", "-q", "--allow-empty", "--amend", "-m", "other"],
    );
    f.more_code("K-1");
    f.until("K-1", Run::is_ready);
    let (_, job) = f.jobs().remove(1);
    assert_eq!((&job.from, &job.to, job.whole), (&start, &head(&api), true));
}

#[test]
fn without_commits_there_is_nothing_to_review() {
    let f = Fixture::reviewing();
    let api = f.tmp.path().join("api");
    repo(&api);
    let chat = f.start("K-1");
    f.end(&chat, SOLUTION);
    f.ask_approval_from("K-1", &api, &head(&api));
    f.settle();
    f.end(&f.chat("K-1", "code"), CODE);
    f.until("K-1", Run::is_ready);
    assert!(f.jobs().is_empty());
}

#[test]
fn one_review_at_once() {
    let f = Fixture::reviewing();
    lock(&f.world.config).tasks = 9;
    f.world.long_review.store(true, SeqCst);
    f.coded("K-1");
    f.begun(1);
    f.coded("K-2");
    f.is("K-1", "review", Working, None);
    f.is("K-2", "review", Waiting, None);
    assert_eq!(f.jobs().len(), 1);
    f.world.long_review.store(false, SeqCst);
    f.until("K-2", Run::is_ready);
    // As many as the user says.
    f.world.long_review.store(true, SeqCst);
    lock(&f.world.config).reviews = 2;
    for key in ["K-3", "K-4", "K-5"] {
        f.coded(key);
    }
    f.begun(4);
    f.is("K-4", "review", Working, None);
    f.is("K-5", "review", Waiting, None);
    f.world.long_review.store(false, SeqCst);
    f.until("K-5", Run::is_ready);
}

#[test]
fn another_review_waits_for_the_end_of_the_stopped_one() {
    let f = Fixture::reviewing();
    lock(&f.world.config).reviews = 9;
    f.world.long_review.store(true, SeqCst);
    let api = f.coded("K-1");
    f.begun(1);
    commit(&api);
    f.more_code("K-1");
    f.begun(2);
    assert_eq!(f.world.stopped_reviews.load(SeqCst), 1);
    f.world.long_review.store(false, SeqCst);
    f.until("K-1", Run::is_ready);
    assert_eq!(f.pipes.run("K-1").unwrap().commits["api"], head(&api));
}

#[test]
fn commits_that_come_meanwhile_make_it_void() {
    let f = Fixture::reviewing();
    f.world.long_review.store(true, SeqCst);
    let api = f.coded("K-1");
    f.begun(1);
    commit(&api);
    f.world.long_review.store(false, SeqCst);
    f.until("K-1", Run::is_ready);
    assert_eq!(f.jobs().len(), 2);
    assert_eq!(f.jobs()[1].1.to, head(&api));
}

#[test]
fn a_quit_stops_the_review() {
    let mut f = Fixture::reviewing();
    f.world.long_review.store(true, SeqCst);
    f.coded("K-1");
    f.begun(1);
    f.pipes.shutdown();
    // It has waited for its end.
    assert_eq!(f.world.stopped_reviews.load(SeqCst), 1);
    assert_eq!(f.saved("K-1").steps["review"].state, Working);
    // And begins it anew by itself.
    f.world.long_review.store(false, SeqCst);
    f.restart();
    f.until("K-1", Run::is_ready);
}

#[test]
fn closing_stops_the_review() {
    let f = Fixture::reviewing();
    f.world.long_review.store(true, SeqCst);
    f.coded("K-1");
    f.begun(1);
    f.pipes.close("K-1").unwrap();
    f.wait("it goes on", || f.world.stopped_reviews.load(SeqCst) == 1);
    assert_eq!(f.pipes.run("K-1"), None);
}

#[test]
fn a_failed_review_is_tried_once_more() {
    let f = Fixture::reviewing();
    let broken = || Err(Failure::Other("it broke".into()));
    lock(&f.world.reviewed).extend([broken(), broken()]);
    f.coded("K-1");
    f.until("K-1", |run| run.steps["review"].state == NeedsYou);
    f.is("K-1", "review", NeedsYou, failed("it broke"));
    assert_eq!(f.jobs().len(), 2);
    let step = "review".to_string();
    f.pipes.ask("K-1", Event::Retry { step }).unwrap();
    f.until("K-1", Run::is_ready);
}

#[test]
fn a_limit_of_a_review_holds_everyone() {
    let f = Fixture::reviewing();
    let of = Some("seven_day".to_string());
    let limit = Failure::Limit {
        until: Some(2000),
        of,
    };
    lock(&f.world.reviewed).push_back(Err(limit));
    f.coded("K-1");
    f.until("K-1", |run| run.steps["review"].state == Interrupted);
    f.start_waiting("K-2");
    f.world.clock.store(2001, SeqCst);
    f.tick();
    f.until("K-1", Run::is_ready);
    f.is("K-2", "solution", Working, None);
}

#[test]
fn a_moved_branch_is_told() {
    let f = Fixture::reviewing();
    f.world.long_review.store(true, SeqCst);
    let api = f.coded("K-1");
    f.begun(1);
    let moved = || moved(&f.pipes.run("K-1").unwrap());
    commit(&api);
    // It is being checked.
    assert_eq!(moved(), [""; 0]);
    f.world.long_review.store(false, SeqCst);
    f.until("K-1", Run::is_ready);
    assert_eq!(moved(), [""; 0]);
    commit(&api);
    assert_eq!(moved(), ["api"]);
    f.pipes.check_again("K-1").unwrap();
    f.wait("not checked", || moved().is_empty());
    f.until("K-1", Run::is_ready);
    assert_eq!(f.jobs().last().unwrap().1.to, head(&api));
}

#[test]
fn a_worktree_that_is_gone_hides_no_other() {
    let f = Fixture::reviewing();
    let api = f.coded("K-1");
    f.until("K-1", Run::is_ready);
    let mut run = f.pipes.run("K-1").unwrap();
    run.places.insert(
        0,
        Place {
            repo: "web".into(),
            path: f.tmp.path().join("gone"),
            start: "abc".into(),
        },
    );
    commit(&api);
    assert_eq!(moved(&run), ["api"]);
    std::fs::remove_dir_all(&api).unwrap();
    let said = f.pipes.check_again("K-1").unwrap_err();
    assert!(said.contains("api"), "{said}");
}

#[test]
fn commits_made_beside_are_looked_at_for_stored_data() {
    let f = Fixture::reviewing();
    let api = f.tmp.path().join("api");
    repo(&api);
    let chat = f.start("K-1");
    f.end(&chat, SOLUTION);
    f.pipes.ask("K-1", Event::HandOver).unwrap();
    f.ask_approval_from("K-1", &api, &head(&api));
    f.settle();
    commit(&api);
    f.end(&f.chat("K-1", "code"), CODE);
    f.until("K-1", Run::is_ready);
    std::fs::create_dir_all(api.join("migrations")).unwrap();
    std::fs::write(api.join("migrations/1.sql"), "x").unwrap();
    git(&api, &["add", "."]);
    commit(&api);
    f.pipes.check_again("K-1").unwrap();
    f.until("K-1", |run| {
        matches!(run.steps["code"].why, Some(Why::StoredData { .. }))
    });
}

#[test]
fn commits_nobody_has_looked_at_are_looked_at_once() {
    let f = Fixture::reviewing();
    let api = f.coded("K-1");
    f.until("K-1", Run::is_ready);
    let mut run = f.pipes.run("K-1").unwrap();
    run.factory = Some(factory::HandOver {
        at: 1,
        analysis_at: 1,
        hold: None,
        fixes: true,
    });
    std::fs::write(api.join("1.sql"), "x").unwrap();
    git(&api, &["add", "."]);
    commit(&api);
    // As the end of Unit QA's turn has taken them.
    run.commits = commits(&run.places).unwrap();
    let touched = |run: &Run| match come_beside(run).unwrap() {
        Event::Commits(_, touched) => touched.unwrap().len(),
        _ => panic!(),
    };
    assert_eq!(touched(&run), 1);
    let event = come_beside(&run).unwrap();
    run.apply(event, 1).unwrap();
    assert!(matches!(
        run.steps["code"].why,
        Some(Why::StoredData { .. })
    ));
    assert_eq!(touched(&run), 0);
}

#[test]
fn without_a_check_nothing_has_moved() {
    let f = Fixture::reviewing();
    *lock(&f.world.scheme) = Some(Scheme::plain());
    let api = f.coded("K-1");
    f.until("K-1", Run::is_ready);
    commit(&api);
    assert_eq!(moved(&f.pipes.run("K-1").unwrap()), [""; 0]);
}

impl Fixture {
    /// Its scheme has a command, and no other check.
    fn commanding(when_file: Option<&str>) -> Self {
        let f = Fixture::reviewing();
        let mut scheme = Scheme::only_command();
        for step in &mut scheme.steps {
            if let PipeKind::Command {
                when_file: file, ..
            } = &mut step.kind
            {
                *file = when_file.map(String::from);
            }
        }
        *lock(&f.world.scheme) = Some(scheme);
        f
    }

    fn commands(&self) -> Vec<(String, Task)> {
        lock(&self.world.commands).clone()
    }
}

#[test]
fn files_left_beside_a_comparison_do_not_matter() {
    let f = Fixture::reviewing();
    *lock(&f.world.scheme) = Some(Scheme::only_stand());
    let api = f.coded("K-1");
    let plan =
        "```jirmux-result\n{\"points\": [{\"id\": 1, \"check\": \"A\", \"expected\": \"B\"}]}\n```";
    f.end(&f.chat("K-1", "stand-plan"), plan);
    f.until("K-1", |run| run.steps["stand-check"].state == Working);
    std::fs::write(api.join("coverage.out"), "x").unwrap();
    let fits = plan.replace(
        "\"id\": 1",
        "\"id\": 1, \"steps\": [\"C\"], \"verdict\": \"holds\"",
    );
    f.end(&f.chat("K-1", "stand-check"), &fits);
    f.until("K-1", Run::is_ready);
}

#[test]
fn a_command_runs_where_there_are_commits() {
    let f = Fixture::commanding(None);
    let api = f.coded("K-1");
    f.until("K-1", Run::is_ready);
    let start = git(&api, &["rev-parse", "HEAD~1"]).trim().to_string();
    let (key, task) = f.commands().remove(0);
    assert_eq!(
        (key.as_str(), &task.tree, &task.start),
        ("K-1", &api, &start)
    );
    // Other commits, another run; the same ones are not looked at twice.
    f.more_code("K-1");
    f.until("K-1", Run::is_ready);
    assert_eq!(f.commands().len(), 1);
    commit(&api);
    f.more_code("K-1");
    f.until("K-1", Run::is_ready);
    assert_eq!(f.commands().len(), 2);
}

#[test]
fn a_command_does_not_run_without_its_file() {
    let f = Fixture::commanding(Some(".golangci.yml"));
    f.coded("K-1");
    f.until("K-1", Run::is_ready);
    assert!(f.commands().is_empty());
    let run = f.pipes.run("K-1").unwrap();
    let runs = vec![CommandRun::none("api", CommandOutcome::NoFile)];
    assert_eq!(run.steps["lint"].result, Some(StepResult::Command { runs }));
}

#[test]
fn a_command_that_changes_files_says_nothing_of_the_code() {
    let f = Fixture::commanding(None);
    *lock(&f.world.leaves) = Some("made.txt");
    f.coded("K-1");
    f.until("K-1", |run| run.steps["lint"].state == NeedsYou);
    let why = f.pipes.run("K-1").unwrap().steps["lint"].why.clone();
    assert!(
        matches!(&why, Some(Why::Failed { message }) if message.contains("uncommitted") && message.contains("api")),
        "{why:?}"
    );
}

#[test]
fn a_quit_stops_the_command_and_a_start_runs_it_anew() {
    let mut f = Fixture::commanding(None);
    f.world.long_command.store(true, SeqCst);
    f.coded("K-1");
    f.wait("no command", || f.commands().len() == 1);
    f.pipes.shutdown();
    assert!(lock(&f.pipes.own).is_empty());
    f.world.long_command.store(false, SeqCst);
    f.restart();
    f.until("K-1", Run::is_ready);
    assert_eq!(f.commands().len(), 2);
}

#[test]
fn commits_that_come_while_a_command_runs_make_it_void() {
    let f = Fixture::commanding(None);
    f.world.long_command.store(true, SeqCst);
    let api = f.coded("K-1");
    f.wait("no command", || f.commands().len() == 1);
    commit(&api);
    f.world.long_command.store(false, SeqCst);
    f.until("K-1", |run| run.steps["lint"].state == NeedsYou);
    let s = f.step("K-1", "lint");
    assert!(
        matches!(&s.why, Some(Why::Failed { message }) if message.contains("New commits came")),
        "{s:?}"
    );
    assert_eq!(s.result, None);
}

#[test]
fn another_command_waits_for_the_end_of_the_stopped_one() {
    let f = Fixture::commanding(None);
    f.world.long_command.store(true, SeqCst);
    let api = f.coded("K-1");
    f.wait("no command", || f.commands().len() == 1);
    commit(&api);
    f.more_code("K-1");
    f.wait("no other command", || f.commands().len() == 2);
    assert_eq!(f.world.stopped_commands.load(SeqCst), 1);
    f.world.long_command.store(false, SeqCst);
    f.until("K-1", Run::is_ready);
}

#[test]
fn a_command_waits_until_stored_data_made_beside_is_looked_at() {
    let f = Fixture::commanding(None);
    let api = f.tmp.path().join("api");
    repo(&api);
    let chat = f.start("K-1");
    f.end(&chat, SOLUTION);
    f.pipes.ask("K-1", Event::HandOver).unwrap();
    f.ask_approval_from("K-1", &api, &head(&api));
    f.settle();
    commit(&api);
    *lock(&f.world.leaves) = Some("made.txt");
    f.end(&f.chat("K-1", "code"), CODE);
    f.until("K-1", |run| run.steps["lint"].state == NeedsYou);
    *lock(&f.world.leaves) = None;
    std::fs::remove_file(api.join("made.txt")).unwrap();
    std::fs::write(api.join("1.sql"), "x").unwrap();
    git(&api, &["add", "."]);
    commit(&api);
    let step = "lint".to_string();
    f.pipes.ask("K-1", Event::Retry { step }).unwrap();
    f.until("K-1", |run| {
        matches!(run.steps["code"].why, Some(Why::StoredData { .. }))
    });
    f.settle();
    assert_eq!(f.commands().len(), 1);
}

#[test]
fn a_command_does_not_go_on_to_commits_that_came_meanwhile() {
    let f = Fixture::commanding(None);
    let (api, web) = (f.tmp.path().join("api"), f.tmp.path().join("web"));
    let place = |repo_name: &str, path: &Path| {
        repo(path);
        let start = head(path);
        commit(path);
        Place {
            repo: repo_name.into(),
            path: path.into(),
            start,
        }
    };
    let places = vec![place("api", &api), place("web", &web)];
    f.coded("K-1");
    f.until("K-1", Run::is_ready);
    let mut run = f.pipes.run("K-1").unwrap();
    run.commits = commits(&places).unwrap();
    run.places = places;
    let ran = Mutex::new(Vec::new());
    let ended = command_all(&run, "lint", |task| {
        lock(&ran).push(task.repo.clone());
        commit(&web);
        Ok(CommandRun::none(&task.repo, CommandOutcome::Passed))
    });
    assert!(matches!(ended, Err(Broken::Other(e)) if e.contains("New commits came")));
    assert_eq!(*lock(&ran), ["api"]);
}

const PARTS: &str = "```jirmux-result\n{\"text\": \"One\", \"repos\": [{\"name\": \"a\"}, {\"name\": \"b\"}, \
     {\"name\": \"c\"}, {\"name\": \"d\"}], \"decisions\": [], \"parts\": [{\"repo\": \"a\", \"does\": \"A\"}, \
     {\"repo\": \"b\", \"does\": \"B\"}, {\"repo\": \"c\", \"does\": \"C\"}, {\"repo\": \"d\", \"does\": \"D\"}]}\n```";

#[test]
fn parts_are_written_side_by_side_and_looked_at_alone() {
    let f = Fixture::started();
    let chat = f.start("K-1");
    f.end(&chat, PARTS);
    let places = ["a", "b", "c", "d"].map(|name| {
        let path = f.tmp.path().join(name);
        repo(&path);
        let (start, repo) = (head(&path), name.into());
        Place { repo, path, start }
    });
    let approved = Event::Approved {
        version: 1,
        places: places.to_vec(),
        picks: Vec::new(),
    };
    f.pipes.ask("K-1", approved).unwrap();
    f.settle();
    let state = |id: &str| f.step("K-1", id).state;
    let all = ["code/a", "code/b", "code/c", "code/d"];
    assert_eq!(all.map(state), [Working, Working, Working, Waiting]);
    // What another part has not committed yet does not hold this one up.
    std::fs::write(places[1].path.join("new.txt"), "x").unwrap();
    f.end(&f.chat("K-1", "code/a"), CODE);
    assert_eq!(all.map(state), [Done, Working, Working, Working]);
    f.sent();
    f.end(&f.chat("K-1", "code/b"), CODE);
    assert!(f.sent()[0].1.contains("uncommitted changes in: b"));
    let run = f.saved("K-1");
    assert_eq!(run.commits.keys().collect::<Vec<_>>(), ["a"]);
}
