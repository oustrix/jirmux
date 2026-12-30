//! The chats: their state, feed, open requests and processes. The UI gets a
//! snapshot and then numbered updates; everything about a running chat lives
//! here, so it goes on when its page is closed.

use super::account::{self, Limits, Rejected};
use super::agent::{AgentChat, AgentLaunch};
use super::context::ChatContext;
use super::feed::{self, ActionOutput, Feed, Item, Request, str_of};
use super::model::{ContextUse, ModelChoice, ModelState, SavedModel};
use super::modes::SavedMode;
use super::process::{self, ChatProcess, ChatSpec};
use crate::analysis::agent::usage;
use crate::config::lock;
use crate::jira::Issue;
use crate::pipeline::agents::Access;
use crate::proc;
use crate::sessions::plain_text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use ts_rs::TS;

mod events;
mod sending;
mod state;
mod types;

use state::*;
pub use types::*;

/// Commands that go on in another session, which the chat would lose track of.
pub(super) const NEW_SESSION: [&str; 3] = ["clear", "reset", "new"];

const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long Claude Code may take to give a message back.
const UNQUEUE_TIMEOUT: Duration = Duration::from_secs(5);
const TITLE_MAX_CHARS: usize = 200;

/// Tools whose schedule lives in the `claude` process.
const SCHEDULING: [&str; 2] = [CRON, "ScheduleWakeup"];
/// Its schedules come back when a chat is resumed.
const CRON: &str = "CronCreate";

pub const DEFAULT_MODE: &str = "auto";
/// What a chat that only reads shows: its process runs in `dontAsk`.
const READ_MODE: &str = "manual";
const PLAN: &str = "plan";

fn died(why: impl Into<String>) -> ChatError {
    ChatError::new("died", why)
}

/// Without the record the chat would be started as the user's own, with all
/// that they may do.
fn lost_record() -> ChatError {
    ChatError::new(
        "no_agent",
        "The record of what the agent of this chat may do is lost. Delete the chat; if a step of \
         the factory waits for it, Try again there starts a new one",
    )
}

/// Waits for a process that was told to end.
fn wait(ending: Option<JoinHandle<()>>) {
    if let Some(h) = ending {
        let _ = h.join();
    }
}

/// Whether the transcript has the message: as a record's `uuid`, or as the
/// `source_uuid` of one read in the middle of a turn.
fn mentions(transcript: &str, uuid: &str) -> bool {
    transcript.contains(&format!("uuid\":\"{uuid}\""))
}

/// Whether Claude called the tool.
fn uses(transcript: &str, tool: &str) -> bool {
    transcript.contains(&format!("\"name\":\"{tool}\""))
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let m = path.metadata().ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub struct Manager {
    host: Arc<dyn Host>,
    chats: Mutex<HashMap<String, Arc<Mutex<Chat>>>>,
    /// The chat on screen while the window has the focus. Locked after a chat.
    watched: Mutex<Option<String>>,
    stop_timeout: Duration,
    /// Set by `shutdown`: no message is taken and no process started any more.
    /// Read with the chat locked, so that `shutdown`, which locks each chat
    /// later, sees what was started before.
    closed: AtomicBool,
}

impl Manager {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Self::with_stop_timeout(host, STOP_TIMEOUT)
    }

    fn with_stop_timeout(host: Arc<dyn Host>, stop_timeout: Duration) -> Self {
        Manager {
            host,
            chats: Mutex::default(),
            watched: Mutex::default(),
            stop_timeout,
            closed: AtomicBool::new(false),
        }
    }

    fn all(&self) -> Vec<Arc<Mutex<Chat>>> {
        lock(&self.chats).values().cloned().collect()
    }

    fn get(&self, id: &str) -> Result<Arc<Mutex<Chat>>, ChatError> {
        if let Some(c) = lock(&self.chats).get(id) {
            return Ok(c.clone());
        }
        let known = self
            .host
            .known(id)
            .ok_or_else(|| ChatError::new("gone", "Chat not found"))?;
        let dir = self.host.task_dir(&known.key);
        let mut chat = Chat::new(id, &known.key, known.cwd, &dir);
        let saved_mode = self.host.saved_mode(id);
        let marked = saved_mode.as_ref().and_then(|s| s.agent);
        let agent = match self.host.agent(id) {
            // Known to be the user's own, whatever happened to the records.
            Err(_) if marked == Some(false) => None,
            agent => agent?,
        };
        if agent.is_none() && marked == Some(true) {
            return Err(lost_record());
        }
        if let Some(agent) = agent {
            chat.assign(agent);
        }
        if let Some(saved) = saved_mode.filter(|_| !chat.read_only()) {
            chat.mode = saved.mode.clone();
            chat.before_plan = saved.before_plan.clone();
            chat.mode_since = saved.since;
            chat.saved = Some(saved);
        }
        if let Some(saved) = self.host.saved_model(id) {
            chat.model = ModelState::load(saved.clone());
            chat.saved_model = saved;
        }
        chat.rules = self.host.saved_rules(id);
        Ok(lock(&self.chats)
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(chat)))
            .clone())
    }

    /// Numbers and sends an update. The chat stays locked, so updates leave
    /// in order.
    fn push(&self, c: &mut Chat, items: Vec<Item>) {
        self.save_mode(c);
        self.save_model(c);
        self.tell_news(c);
        self.tell_turn(c);
        c.active = Instant::now();
        c.seq += 1;
        let items = items
            .into_iter()
            .filter_map(|item| {
                let at = c.feed.position(item.id())?;
                Some(PlacedItem { at, item })
            })
            .collect();
        self.host.emit(&ChatUpdate {
            id: c.id.clone(),
            seq: c.seq,
            meta: c.meta(),
            items,
        });
    }

    /// Tells the host about an agent's turn, once per start and end. Has to be
    /// called after everything that may start or end one, or give back the
    /// message its end waits for.
    fn tell_turn(&self, c: &mut Chat) {
        if c.agent.is_none() {
            return;
        }
        if c.phase == Phase::Turn {
            if !c.told_start {
                c.told_start = true;
                c.awaited = false;
                c.promised = false;
                self.host.turn_started(&c.id, c.turn);
            }
            return;
        }
        // After a success a waiting message goes on with the same work.
        let goes_on = c.goes_on();
        let over = |e: &mut TurnEnd| e.error.is_some() || e.stopped || !goes_on;
        if let Some(mut end) = c.ended.take_if(over)
            && std::mem::take(&mut c.told_start)
        {
            // Stopped before the waiting message could start.
            end.stopped |= c.stopping;
            // Its process may have died since.
            end.background &= c.background;
            // A stop takes them back, even if Claude Code has not said so yet.
            end.waiting = if end.stopped { Vec::new() } else { c.waiting() };
            end.turn = c.close_turn();
            c.awaited = end.background;
            c.promised = !end.waiting.is_empty();
            self.host.turn_ended(end);
        }
        // Given back before its turn; the work in the background still brings one,
        // and the end of the process is told by who ends it.
        if c.promised && !goes_on && !c.awaited && c.process.is_some() {
            let why = "The message was given back unread";
            self.tell_no_turn(c, Some(ChatError::new("error", why)));
        }
    }

    /// No turn will follow the background work or the waiting message the host was
    /// told of: it was stopped, its process died or the message was given back
    /// (`error`).
    fn tell_no_turn(&self, c: &mut Chat, error: Option<ChatError>) {
        let awaited = c.is_awaited();
        c.awaited = false;
        c.promised = false;
        if awaited {
            self.host.turn_ended(TurnEnd {
                chat: c.id.clone(),
                turn: c.close_turn(),
                stopped: error.is_none(),
                error,
                ..TurnEnd::default()
            });
        }
    }

    /// Tells the user what is new, unless they are looking at the chat.
    fn tell_news(&self, c: &mut Chat) {
        let watched = self.is_watched(&c.id);
        if watched {
            c.unseen = None;
        }
        let mut news = Vec::new();
        for p in c.pending.iter_mut().filter(|p| !p.told) {
            p.told = true;
            news.push((ChatState::NeedsYou, Some(p.asks)));
        }
        if c.pending.is_empty()
            && !c.told
            && let Some(how) = c.unseen
        {
            c.told = true;
            news.push((how, None));
        }
        if watched || news.is_empty() {
            return;
        }
        if let Some(chat) = self.active_chat(c) {
            for (state, asks) in news {
                let chat = chat.clone();
                self.host.notify(&ActiveChat {
                    state,
                    asks,
                    ..chat
                });
            }
        }
    }

    fn active_chat(&self, c: &Chat) -> Option<ActiveChat> {
        let working = c.at_work().then_some(ChatState::Working);
        Some(ActiveChat {
            id: c.id.clone(),
            state: c.news().or(working)?,
            asks: c.pending.first().map(|p| p.asks),
            title: match &c.agent {
                Some(a) => Some(a.title.clone()),
                None => self.host.title(&c.id, &c.key).or_else(|| c.first_message()),
            },
            issue: c.issue.clone()?,
            agent: c.agent.is_some(),
        })
    }

    /// The transcript's length now.
    fn transcript_len(&self, c: &Chat) -> u64 {
        let path = self.host.transcript(&c.id, &c.cwd);
        path.and_then(|p| stamp_of(&p)).map_or(0, |(_, len)| len)
    }

    /// The mode in memory is the newest: what the transcript holds so far is
    /// older, written by jirmux's own process or before the user's choice.
    fn chose_mode(&self, c: &mut Chat) {
        c.mode_since = self.transcript_len(c);
        self.save_mode(c);
    }

    fn mode_to_save(&self, c: &Chat) -> SavedMode {
        let mode = c.pending_mode.clone().unwrap_or_else(|| c.mode.clone());
        // A pending Plan is made from the mode now.
        let before_plan = if mode == PLAN && c.mode != PLAN {
            c.mode.clone()
        } else {
            c.before_plan.clone()
        };
        SavedMode {
            mode,
            before_plan,
            since: c.mode_since,
            agent: Some(c.agent.is_some()),
        }
    }

    /// Keeps the mode on disk when it changed: Claude Code records a mode
    /// only with the next message.
    fn save_mode(&self, c: &mut Chat) {
        let saved = self.mode_to_save(c);
        if c.saved.as_ref() != Some(&saved) {
            // Best effort: a mode not saved is the transcript's after a restart.
            let _ = self.host.save_mode(&c.id, &saved);
            c.saved = Some(saved);
        }
    }

    /// The same as `chose_mode`, for a process that is gone: the mode and the
    /// model in memory are the newest.
    fn settle(&self, c: &mut Chat) {
        self.chose_mode(c);
        c.model.settle(c.mode_since);
        self.save_model(c);
    }

    fn save_model(&self, c: &mut Chat) {
        let saved = c.model.saved();
        if c.saved_model != saved {
            self.host.save_model(&c.id, &saved);
            c.saved_model = saved;
        }
    }

    /// Ends the chat's process, if there is one, and waits for it. Returns the
    /// requests this closed.
    fn end_process(&self, c: &mut Chat) -> Vec<Item> {
        let (closed, ending) = c.drop_process();
        let had = ending.is_some();
        wait(ending);
        self.sort_messages(c);
        if had {
            self.settle(c);
        }
        closed
    }

    /// For a chat whose process is gone: what Claude Code wrote down does not
    /// wait any more, and the messages of the turn that it did not write down
    /// wait for the user.
    fn sort_messages(&self, c: &mut Chat) {
        let mut sent = std::mem::take(&mut c.earlier);
        sent.extend(c.last.take());
        if sent.is_empty() && c.queue.is_empty() {
            return;
        }
        let text = self.transcript_text(c);
        c.queue.retain(|q| !mentions(&text, &q.id));
        sent.retain(|m| !mentions(&text, &m.uuid));
        c.requeue(sent, true);
    }

    fn transcript_text(&self, c: &Chat) -> String {
        let path = self.host.transcript(&c.id, &c.cwd);
        let bytes = path.and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Reads the transcript again if it changed. Not while there is a process:
    /// then the feed is ahead of the file.
    fn reload(&self, c: &mut Chat) {
        if c.process.is_some() || c.phase == Phase::Turn {
            return;
        }
        let Some(path) = self.host.transcript(&c.id, &c.cwd) else {
            return;
        };
        let Some(stamp) = stamp_of(&path) else { return };
        if c.read.as_ref().is_some_and(|r| r.stamp == stamp) {
            return;
        }
        if c.mode_since > stamp.1 {
            // Written anew.
            c.mode_since = 0;
        }
        let Ok(mut file) = std::fs::File::open(&path) else {
            return;
        };
        // Transcripts only grow: what was read stays, unless this one was
        // written anew.
        let mut end = c.read.take().map_or(0, |r| r.end);
        if end > stamp.1 || file.seek(SeekFrom::Start(end)).is_err() {
            end = 0;
        }
        if end == 0 {
            let _ = file.rewind();
            c.feed = Feed::new(&self.host.task_dir(&c.key));
        }
        let end = c.feed.read(BufReader::new(file), end);
        c.read = Some(Read { stamp, end });
        c.seq += 1;
        self.adopt_mode(c);
        c.model.adopt(&c.feed.reply, stamp.1);
    }

    /// Takes over the mode the chat was given elsewhere.
    fn adopt_mode(&self, c: &mut Chat) {
        if c.read_only() {
            return;
        }
        let modes = &c.feed.modes;
        let Some((mode, at)) = &modes.last else {
            return;
        };
        if *at <= c.mode_since {
            return;
        }
        // A mode recorded before the user's last choice is older than it.
        if let Some((before, _)) = modes
            .before_plan
            .as_ref()
            .filter(|(_, at)| *at > c.mode_since)
        {
            c.before_plan = ui_mode(before).to_string();
        } else if c.mode != PLAN {
            c.before_plan = c.mode.clone();
        }
        c.mode = ui_mode(mode).to_string();
        c.mode_since = *at;
    }

    fn writable(&self, c: &Chat) -> bool {
        c.cwd.is_dir() || c.cwd == self.host.task_dir(&c.key)
    }

    /// The chat with its last `limit` items.
    pub fn snapshot(&self, id: &str, limit: usize) -> Result<ChatSnapshot, ChatError> {
        let chat = self.get(id)?;
        self.forget_others(id);
        let mut c = lock(&chat);
        c.check_alive()?;
        self.reload(&mut c);
        let items = c.feed.items();
        let from = items.len().saturating_sub(limit);
        Ok(ChatSnapshot {
            id: id.into(),
            seq: c.seq,
            meta: c.meta(),
            items: items[from..].to_vec(),
            from,
            writable: self.writable(&c),
        })
    }

    /// Frees the feeds of chats that are only read; they load again when opened.
    fn forget_others(&self, id: &str) {
        for chat in self.all() {
            let Ok(mut c) = chat.try_lock() else { continue };
            let resting = c.process.is_none() && c.phase == Phase::Idle;
            if c.id != id && resting && c.read.is_some() {
                c.feed = Feed::new(&self.host.task_dir(&c.key));
                c.read = None;
            }
        }
    }

    pub fn output(&self, id: &str, action: &str) -> Result<ActionOutput, ChatError> {
        Ok(lock(&*self.get(id)?).feed.output(action))
    }

    /// A new chat of the task; the one nothing was sent in, if there is one.
    pub fn create(&self, key: &str) -> String {
        let mut chats = lock(&self.chats);
        let draft = chats.values().find_map(|c| {
            let c = lock(c);
            // A chat whose feed was let go looks empty, but has a transcript.
            let draft = c.key == key
                && c.agent.is_none()
                && c.is_draft()
                && self.host.transcript(&c.id, &c.cwd).is_none();
            draft.then(|| c.id.clone())
        });
        if let Some(id) = draft {
            return id;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let dir = self.host.task_dir(key);
        let chat = Chat::new(&id, key, dir.clone(), &dir);
        chats.insert(id.clone(), Arc::new(Mutex::new(chat)));
        id
    }

    /// A new chat of an agent, with what it is started with for its whole life.
    /// Fails when that cannot be kept: after a restart the chat would pass for
    /// the user's own.
    pub fn create_agent(&self, chat: AgentChat, model: ModelChoice) -> Result<String, ChatError> {
        if !model.is_valid() {
            return Err(ChatError::new("error", "Unknown model or effort"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let dir = self.host.task_dir(&chat.key);
        let mut c = Chat::new(&id, &chat.key, dir.clone(), &dir);
        c.assign(chat.clone());
        let mark = self.mode_to_save(&c);
        self.host.save_mode(&id, &mark)?;
        c.saved = Some(mark);
        self.host.save_agent(&id, &chat)?;
        c.model = ModelState::load(SavedModel {
            choice: model,
            ..Default::default()
        });
        self.save_model(&mut c);
        lock(&self.chats).insert(id.clone(), Arc::new(Mutex::new(c)));
        Ok(id)
    }

    /// For how long nothing has come from a turn without an open request. Between
    /// turns, for how long nothing has come of what the host still waits for: the
    /// background work it was told of, or the turn of a waiting message. The end of
    /// the last one is held for that (`Chat::ended`), or was told already
    /// (`Chat::promised`).
    pub fn quiet_for(&self, id: &str) -> Option<Quiet> {
        let chat = lock(&self.chats).get(id).cloned()?;
        let c = lock(&chat);
        let silent = c.owes_more() && c.pending.is_empty();
        silent.then(|| Quiet {
            time: c.active.elapsed(),
            // A waiting message does not wait for the work.
            beside_work: c.phase == Phase::Turn && c.background,
        })
    }

    /// Chats of a task: new ones the index does not have yet, then `indexed`.
    pub fn list(&self, key: &str, indexed: Vec<ChatSummary>) -> Vec<ChatSummary> {
        let mut indexed = indexed;
        for s in &mut indexed {
            // One that cannot be told keeps the index's title.
            if let Ok(Some(agent)) = self.host.agent(&s.id) {
                s.title = Some(agent.title);
            }
        }
        let mut out = Vec::new();
        for chat in self.all() {
            let c = lock(&chat);
            if let Some(s) = indexed.iter_mut().find(|s| s.id == c.id) {
                s.state = c.state();
            } else if c.key == key {
                let sent = c.feed.items().iter();
                let sent = sent.filter(|i| matches!(i, Item::User { .. })).count();
                out.push(ChatSummary {
                    id: c.id.clone(),
                    title: match &c.agent {
                        Some(a) => Some(a.title.clone()),
                        None => c.first_message(),
                    },
                    last_activity: None,
                    user_messages: sent as u32,
                    state: c.state(),
                });
            }
        }
        // Untouched drafts on top, then a stable order.
        out.sort_by(|a, b| (a.user_messages, &a.id).cmp(&(b.user_messages, &b.id)));
        out.extend(indexed);
        out
    }

    pub fn answer(&self, id: &str, item_id: &str, answer: Answer) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        let gone = || ChatError::new("gone", "Claude no longer waits for this answer");
        let at = c
            .pending
            .iter()
            .position(|p| p.item_id == item_id)
            .ok_or_else(gone)?;
        let Some(Item::Request { request, .. }) = c.feed.get(item_id) else {
            return Err(gone());
        };
        let Pending {
            request_id,
            input,
            by_agent,
            rules,
            ..
        } = c.pending[at].clone();
        // Denying ends the turn: its failure is expected. The turn goes on
        // when it was an agent that asked.
        let denied = matches!(answer, Answer::Deny) && !by_agent;
        let in_chat = matches!(answer, Answer::AllowInChat);
        let mut mode = None;
        let (reply, text) = match (request, answer) {
            (Request::Permission { .. }, Answer::Allow) => {
                (process::allow(&request_id, &input, None), "Allowed".into())
            }
            (Request::Permission { .. }, Answer::AllowInChat) if !rules.is_empty() => (
                process::allow(&request_id, &input, Some(json!(rules))),
                "Allowed in this chat".into(),
            ),
            (Request::Permission { .. }, Answer::Deny) => (
                process::deny(&request_id, &feed::denied_message(), true),
                "Denied".to_string(),
            ),
            (Request::Questions { .. }, Answer::Answers { answers }) => {
                let answers = json!(answers);
                let text = feed::answers_text(&answers);
                let mut input = input;
                input["answers"] = answers;
                (process::allow(&request_id, &input, None), text)
            }
            (Request::Plan { .. }, Answer::Approve) if c.read_only() => {
                (process::allow(&request_id, &input, None), "Approved".into())
            }
            (Request::Plan { .. }, Answer::Approve) => {
                let back = c.before_plan.clone();
                let rule = json!([{"type": "setMode", "mode": back, "destination": "session"}]);
                mode = Some(back);
                (
                    process::allow(&request_id, &input, Some(rule)),
                    "Approved".into(),
                )
            }
            (Request::Plan { .. }, Answer::SendBack { comment }) => {
                let comment = comment.trim();
                if comment.is_empty() {
                    return Err(ChatError::new("error", "Say what to change in the plan"));
                }
                (
                    process::deny(&request_id, &feed::send_back_message(comment), false),
                    format!("Sent back: {comment}"),
                )
            }
            _ => {
                return Err(ChatError::new(
                    "error",
                    "This answer does not fit the request",
                ));
            }
        };
        let p = c.process.as_ref().ok_or_else(gone)?;
        if denied {
            c.cancel_waiting(p);
        }
        p.send(&reply).map_err(|e| ChatError::new("died", e))?;
        c.pending.remove(at);
        c.stopping |= denied;
        if in_chat {
            for rule in process::settings_rules(&rules, &c.cwd) {
                if !c.rules.contains(&rule) {
                    c.rules.push(rule);
                }
            }
            self.host.save_rules(id, &c.rules);
        }
        if let Some(m) = mode {
            c.mode = m;
            self.chose_mode(&mut c);
        }
        let items = c.feed.resolve(item_id, Some(&text)).into_iter().collect();
        self.push(&mut c, items);
        Ok(())
    }

    pub fn set_mode(&self, id: &str, mode: &str) -> Result<(), ChatError> {
        if ui_mode(mode) != mode {
            return Err(ChatError::new("error", format!("Unknown mode: {mode}")));
        }
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        if c.read_only() {
            return Err(ChatError::new(
                "fixed_mode",
                "This agent only reads: the mode of its chat cannot be changed",
            ));
        }
        if c.phase == Phase::Turn {
            c.pending_mode = (c.mode != mode).then(|| mode.to_string());
        } else {
            c.switch_mode(mode);
        }
        self.chose_mode(&mut c);
        self.push(&mut c, Vec::new());
        Ok(())
    }

    /// What `want` leaves out stays as it is.
    pub fn set_model(&self, id: &str, want: ModelChoice) -> Result<(), ChatError> {
        if !want.is_valid() {
            return Err(ChatError::new("error", "Unknown model or effort"));
        }
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        let (in_turn, running) = (c.phase == Phase::Turn, c.process.is_some());
        let requests = c.model.choose(want, in_turn, running);
        c.tell(requests);
        if !in_turn && c.phase != Phase::Failed {
            // A refusal of the model before.
            c.error = None;
        }
        let len = self.transcript_len(&c);
        c.model.settle(len);
        self.push(&mut c, Vec::new());
        Ok(())
    }

    /// Interrupts the turn; a process that does not react is killed. Returns the
    /// last turn of an agent's chat, begun or awaited: its end may be told already.
    /// What an
    /// agent of the pipeline runs in the background is stopped too: an interrupt
    /// does not reach it, so its process ends.
    pub fn stop(&self, id: &str) -> Result<u64, ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        // The next one has not begun.
        let to_come = c.told_start || c.is_awaited();
        let last = if to_come { c.turn } else { c.turn - 1 };
        if c.agent.is_some() && c.phase != Phase::Turn && (c.background || c.is_awaited()) {
            c.stopping = true;
            let closed = self.end_process(&mut c);
            if c.phase == Phase::Finished {
                c.end_turn(Phase::Idle);
            }
            self.push(&mut c, closed);
            c.stopping = false;
            self.tell_no_turn(&mut c, None);
            return Ok(last);
        }
        // Between two turns that a waiting message joins it is that message
        // that has to be taken back.
        if !c.at_work() && c.ended.is_none() {
            return Ok(last);
        }
        c.stopping = true;
        c.stops_all = true;
        c.interrupting = c.process.is_some();
        if let Some(p) = &c.process {
            let _ = p.send(&process::interrupt(&format!(
                "stop:{}",
                uuid::Uuid::new_v4()
            )));
        }
        let (turn, timeout) = (c.turns, self.stop_timeout);
        let weak = Arc::downgrade(&chat);
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            if let Some(chat) = weak.upgrade() {
                let c = lock(&chat);
                if (c.at_work() || c.ended.is_some())
                    && c.turns == turn
                    && let Some(p) = &c.process
                {
                    // `on_exit` does the rest.
                    p.end();
                }
            }
        });
        Ok(last)
    }

    /// The user has read the error.
    pub fn dismiss_error(&self, id: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        c.check_alive()?;
        c.error = None;
        if c.phase == Phase::Failed {
            c.unseen = None;
            c.phase = if c.process.is_some() {
                Phase::Finished
            } else {
                Phase::Idle
            };
        }
        self.push(&mut c, Vec::new());
        Ok(())
    }

    /// Ends the processes of chats nothing has happened in for `idle`; the next
    /// message starts them again. Not of the watched one: the user may be
    /// writing in it.
    pub fn stop_idle(&self, idle: Duration) {
        for chat in self.all() {
            let Ok(mut c) = chat.try_lock() else { continue };
            let watched = self.is_watched(&c.id);
            if watched || c.active.elapsed() < idle || !c.rests() {
                continue;
            }
            let closed = self.end_process(&mut c);
            c.end_turn(Phase::Idle);
            self.push(&mut c, closed);
        }
    }

    /// Hides the chat for good and ends its process; refused while Claude
    /// works or waits for the user.
    pub fn delete(&self, id: &str) -> Result<(), ChatError> {
        let chat = lock(&self.chats).get(id).cloned();
        let Some(chat) = chat else {
            return self.host.hide(id);
        };
        let mut c = lock(&chat);
        if c.at_work() {
            return Err(ChatError::new("busy", "Stop the chat before deleting it"));
        }
        // Hidden before it leaves the map: `get` must not bring it back.
        self.host.hide(id)?;
        c.deleted = true;
        if let Some(held) = &mut c.ended {
            // The message it waits for goes with the chat.
            held.stopped = true;
        }
        let (closed, ending) = c.drop_process();
        if c.unseen.take().is_some() {
            self.push(&mut c, closed);
        }
        self.tell_turn(&mut c);
        // Gone from the map only once nothing of it runs: `shutdown` waits
        // for what the map holds.
        wait(ending);
        drop(c);
        lock(&self.chats).remove(id);
        Ok(())
    }

    /// Whether Claude Code has written anything down of the chat: one it has
    /// not is open nowhere else.
    pub fn has_transcript(&self, id: &str) -> bool {
        self.get(id).is_ok_and(|chat| {
            let c = lock(&chat);
            self.host.transcript(&c.id, &c.cwd).is_some()
        })
    }

    /// Has a process, working or not.
    pub fn is_running(&self, id: &str) -> bool {
        let chat = lock(&self.chats).get(id).cloned();
        chat.is_some_and(|c| lock(&c).process.is_some())
    }

    /// Processes of all chats.
    pub fn pids(&self) -> Vec<u32> {
        self.all()
            .iter()
            .filter_map(|c| lock(c).process.as_ref().map(ChatProcess::pid))
            .collect()
    }

    /// How many chats work or wait for the user.
    pub fn busy(&self) -> usize {
        self.all().iter().filter(|c| lock(c).at_work()).count()
    }

    /// How many chats have work or messages a quit would interrupt or lose.
    pub fn unfinished(&self) -> usize {
        let chats = self.all();
        chats.iter().filter(|c| lock(c).unfinished()).count()
    }

    /// The most urgent first.
    pub fn active(&self) -> Vec<ActiveChat> {
        let mut active: Vec<_> = self
            .all()
            .iter()
            .filter_map(|c| self.active_chat(&lock(c)))
            .collect();
        active.sort_by(|a, b| {
            let by = |c: &ActiveChat| (c.issue.key.clone(), c.id.clone());
            b.state.cmp(&a.state).then_with(|| by(a).cmp(&by(b)))
        });
        active
    }

    /// The chat on screen while the window has the focus, if any: the user
    /// sees by themselves what happens in it.
    pub fn watch(&self, id: Option<&str>) {
        *lock(&self.watched) = id.map(String::from);
        let chat = id.and_then(|id| lock(&self.chats).get(id).cloned());
        if let Some(chat) = chat {
            let mut c = lock(&chat);
            if c.unseen.is_some() {
                self.push(&mut c, Vec::new());
            }
        }
    }

    /// No pipeline tells about the agent's turn that has ended, `failed` or
    /// well: it is told as one of the user's chats. Not asked at the end
    /// itself, where the chat is locked.
    pub fn unheard(&self, id: &str, failed: bool) {
        let Some(chat) = lock(&self.chats).get(id).cloned() else {
            return;
        };
        let mut c = lock(&chat);
        let how = match failed {
            true if c.phase == Phase::Failed => ChatState::Failed,
            // Its process may have gone since.
            false if matches!(c.phase, Phase::Finished | Phase::Idle) => ChatState::Finished,
            // Another turn has begun, or it was only the work in the background.
            _ => return,
        };
        c.unseen = Some(how);
        c.told = false;
        self.push(&mut c, Vec::new());
    }

    pub fn is_watched(&self, id: &str) -> bool {
        lock(&self.watched).as_deref() == Some(id)
    }

    /// Interrupts what is running, waits up to `grace`, ends every process.
    /// From here on every message is refused.
    pub fn shutdown(&self, grace: Duration) {
        self.closed.store(true, Ordering::SeqCst);
        for chat in self.all() {
            let mut c = lock(&chat);
            // An end that is held is of a turn that was not cut off.
            c.stopping |= c.at_work();
            if c.at_work()
                && let Some(p) = &c.process
            {
                let _ = p.send(&process::interrupt("quit"));
            }
        }
        let end = Instant::now() + grace;
        while self.busy() > 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let ending: Vec<_> = self
            .all()
            .into_iter()
            .filter_map(|chat| {
                let mut c = lock(&chat);
                c.end_turn(Phase::Idle);
                let ending = c.drop_process().1;
                self.tell_turn(&mut c);
                let ending = ending?;
                drop(c);
                Some((chat, ending))
            })
            .collect();
        for (chat, ending) in ending {
            wait(Some(ending));
            // What its process recorded is older than the mode it ends with.
            self.settle(&mut lock(&chat));
        }
    }
}

#[cfg(test)]
mod tests;
