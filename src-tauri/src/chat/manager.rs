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

/// From the least urgent to the most.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatState {
    NotRunning,
    Working,
    Finished,
    Failed,
    NeedsYou,
}

/// What Claude waits for.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Ask {
    Permission,
    Question,
    Plan,
}

/// `code`: `not_found`, `auth`, `limit`, `died`, `folder`, `busy`, `empty`,
/// `new_chat`, `gone`, `taken`, `fixed_mode`, `quitting`, `no_agent` or `error`.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ChatError {
    pub code: String,
    pub message: String,
    /// Unix seconds, with `limit`.
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
    /// Which limit, with `limit`: Claude Code's name of it, if it told one. Only
    /// for the pipeline.
    #[serde(skip)]
    pub limit: Option<String>,
}

impl ChatError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        ChatError {
            code: code.into(),
            message: message.into(),
            resets_at: None,
            limit: None,
        }
    }
}

/// A message Claude has not read yet, or lost.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    /// Claude Code does not have it (any more): it waits for the user.
    pub held: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ChatMeta {
    pub state: ChatState,
    /// With `needs_you`.
    pub asks: Option<Ask>,
    /// It finished or failed, and the user has not looked at it since.
    pub unseen: bool,
    /// `auto`, `manual`, `acceptEdits` or `plan`.
    pub mode: String,
    /// An agent's chat that may change nothing: its mode is fixed.
    pub read_only: bool,
    /// Chosen during a turn, applied when it ends.
    pub pending_mode: Option<String>,
    /// What answers now, or will after this turn.
    pub model: ModelChoice,
    /// Chosen during a turn, applied when it ends.
    pub model_pending: bool,
    pub context: Option<ContextUse>,
    pub error: Option<ChatError>,
    pub queue: Vec<QueuedMessage>,
}

#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct ChatSnapshot {
    pub id: String,
    /// The number of the last update that is in it.
    #[ts(type = "number")]
    pub seq: u64,
    pub meta: ChatMeta,
    pub items: Vec<Item>,
    /// How many older items there are.
    pub from: usize,
    /// False when the chat's folder is gone.
    pub writable: bool,
}

/// An item and its place in the whole feed.
#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct PlacedItem {
    pub at: usize,
    pub item: Item,
}

/// Sent as `chat-update`: `items` were added or changed.
#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct ChatUpdate {
    pub id: String,
    #[ts(type = "number")]
    pub seq: u64,
    pub meta: ChatMeta,
    pub items: Vec<PlacedItem>,
}

#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct ChatSummary {
    pub id: String,
    pub title: Option<String>,
    pub last_activity: Option<String>,
    pub user_messages: u32,
    pub state: ChatState,
}

/// A chat that works, waits for the user or has ended a turn unseen.
#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct ActiveChat {
    pub id: String,
    pub title: Option<String>,
    pub issue: Issue,
    pub state: ChatState,
    /// With `needs_you`.
    pub asks: Option<Ask>,
    /// The chat of a pipeline's agent.
    pub agent: bool,
}

#[derive(Deserialize, Clone, Debug, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Answer {
    Allow,
    /// Allow, and the rules the request suggests from now on in this chat.
    AllowInChat,
    Deny,
    Answers {
        /// By question; several labels are joined with `, `.
        answers: BTreeMap<String, String>,
    },
    Approve,
    SendBack {
        comment: String,
    },
}

/// A chat found in the session index.
#[derive(Clone, Debug)]
pub struct Known {
    pub key: String,
    pub cwd: PathBuf,
}

/// What it takes to start `claude` for a chat.
pub struct Launch {
    pub bin: PathBuf,
    pub env: BTreeMap<String, String>,
    pub context: ChatContext,
    /// With an agent's chat only.
    pub agent: Option<AgentLaunch>,
}

/// A message an agent's chat has taken.
#[derive(Clone, Debug, PartialEq)]
pub struct Taken {
    pub message: String,
    /// The turn whose end tells whether it was read: the one that runs, or the
    /// next one. An end of an earlier turn may still be on its way.
    pub turn: u64,
}

/// A message that was sent. `lost`: the process was dying at work and did not take
/// it, which the end of its turn tells like one that was not read.
struct Sending {
    taken: Taken,
    lost: Option<ChatError>,
}

impl Sending {
    /// For the user, who still has the text.
    fn arrived(self) -> Result<(), ChatError> {
        self.lost.map_or(Ok(()), Err)
    }
}

/// What Claude said at the end of a turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnAnswer {
    pub text: String,
    /// The messages it read in that turn.
    pub read: Vec<String>,
    /// The commands that ended in that turn, of an agent that may run some.
    pub ran: Vec<Ran>,
}

/// A command Claude Code ran to its end, as the stream tells.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ran {
    pub command: String,
    /// It ended with 0.
    pub ok: bool,
}

/// How a turn of an agent's chat ended. Turns that waiting messages join
/// together count as one.
#[derive(Clone, Debug, Default)]
pub struct TurnEnd {
    pub chat: String,
    /// Grows with every end of the chat, while jirmux runs.
    pub turn: u64,
    /// Of all the joined turns; empty when no turn ran: only background work has
    /// ended, or a waiting message never started its turn.
    pub answers: Vec<TurnAnswer>,
    /// Messages not read yet that start the next turn: a `turn_started` or
    /// another `turn_ended` follows, as with `background`. Whatever else was sent
    /// for this turn and is not in `answers` is lost, also after a good answer:
    /// it was given back, or the process died before it read it.
    pub waiting: Vec<String>,
    pub error: Option<ChatError>,
    /// The user stopped it or deleted the chat, or jirmux quits.
    pub stopped: bool,
    pub tokens: u64,
    /// Commands or agents of the chat go on: Claude starts a turn of its own
    /// when they are over. A `turn_started` or another `turn_ended` follows, the
    /// latter when they are stopped or the process dies.
    pub background: bool,
}

#[cfg(test)]
impl TurnEnd {
    pub fn of(chat: &str) -> TurnEnd {
        TurnEnd {
            chat: chat.into(),
            ..TurnEnd::default()
        }
    }

    /// A good one.
    pub fn saying(chat: &str, text: &str) -> TurnEnd {
        let answer = TurnAnswer {
            text: text.into(),
            ..TurnAnswer::default()
        };
        TurnEnd {
            turn: 1,
            answers: vec![answer],
            tokens: 7,
            ..TurnEnd::of(chat)
        }
    }

    pub fn text(&self) -> &str {
        self.answers.last().map_or("", |a| &a.text)
    }
}

/// For how long nothing has come from a chat that should say something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quiet {
    pub time: Duration,
    /// It is in a turn while commands or agents go on in the background: the turn
    /// may be waiting for them.
    pub beside_work: bool,
}

/// The rest of the app, as the chats see it.
pub trait Host: Send + Sync + 'static {
    fn known(&self, id: &str) -> Option<Known>;
    /// The transcript, if it exists.
    fn transcript(&self, id: &str, cwd: &Path) -> Option<PathBuf>;
    fn task_dir(&self, key: &str) -> PathBuf;
    /// `agent`: whose the chat `id` is; `Launch.agent` is made from it. Called
    /// with the chat locked.
    fn launch(
        &self,
        id: &str,
        agent: Option<&AgentChat>,
        issue: &Issue,
        cwd: &Path,
    ) -> Result<Launch, ChatError>;
    /// The agent the chat belongs to. An error when that cannot be told: the
    /// chat may not pass for the user's own then.
    fn agent(&self, id: &str) -> Result<Option<AgentChat>, ChatError>;
    fn save_agent(&self, id: &str, chat: &AgentChat) -> Result<(), ChatError>;
    /// A turn of an agent's chat started; exactly one `turn_ended` follows, with
    /// the same number. Both are called with the chat locked: they must not wait.
    fn turn_started(&self, chat: &str, turn: u64);
    fn turn_ended(&self, end: TurnEnd);
    fn saved_mode(&self, id: &str) -> Option<SavedMode>;
    fn save_mode(&self, id: &str, mode: &SavedMode) -> Result<(), ChatError>;
    fn saved_model(&self, id: &str) -> Option<SavedModel>;
    fn save_model(&self, id: &str, model: &SavedModel);
    fn saved_rules(&self, id: &str) -> Vec<String>;
    fn save_rules(&self, id: &str, rules: &[String]);
    /// A turn told how much of the account's limits is used.
    fn limits(&self, limits: Limits);
    /// From now on the chat is not `known`.
    fn hide(&self, id: &str) -> Result<(), ChatError>;
    fn emit(&self, update: &ChatUpdate);
    /// What the index calls the chat.
    fn title(&self, id: &str, key: &str) -> Option<String>;
    /// The chat needs the user's attention now. Called with the chat locked:
    /// must not wait.
    fn notify(&self, chat: &ActiveChat);
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// No process, or one that has not been asked anything.
    Idle,
    Turn,
    Finished,
    Failed,
}

/// A `can_use_tool` request Claude waits on.
#[derive(Clone)]
struct Pending {
    request_id: String,
    item_id: String,
    asks: Ask,
    input: Value,
    /// An agent asks, not the chat itself: a denial ends the agent only.
    by_agent: bool,
    /// What "Allow in this chat" sends.
    rules: Vec<Value>,
    /// The user was told about it, or saw it come.
    told: bool,
}

/// A message given to Claude Code that is in the feed.
#[derive(Clone)]
struct Sent {
    /// The id of its record.
    uuid: String,
    text: String,
    /// Until then Claude may be in a turn of its own, which jirmux sees only
    /// once the answer starts.
    read: bool,
    /// Claude Code has put it in its queue.
    queued: bool,
}

struct Read {
    stamp: (SystemTime, u64),
    /// The end of the last complete line.
    end: u64,
}

struct Chat {
    id: String,
    key: String,
    cwd: PathBuf,
    /// Never changes once the chat is in the manager.
    agent: Option<AgentChat>,
    /// The host was told of a turn's start and not of its end yet.
    told_start: bool,
    /// The number of the turn that runs, or else of the next one.
    turn: u64,
    /// What Claude has read in this turn, for the host.
    heard: Vec<String>,
    /// The commands of that turn that run now, by the id of the call, and those
    /// that have ended.
    running: HashMap<String, String>,
    ran: Vec<Ran>,
    /// How that turn ended, until the host is told.
    ended: Option<TurnEnd>,
    /// The host was told of an end with `background`, and of nothing since.
    awaited: bool,
    /// The turn of a waiting message is to come: the host was told of an end with
    /// `waiting`, or has sent one between two turns, and heard nothing since.
    promised: bool,
    /// Known once a message is sent from here.
    issue: Option<Issue>,
    feed: Feed,
    /// The transcript as `feed` read it; `None` when the feed has more, or
    /// nothing.
    read: Option<Read>,
    seq: u64,
    phase: Phase,
    mode: String,
    /// Modes recorded before this byte of the transcript are older than `mode`.
    mode_since: u64,
    /// What was last saved of the mode.
    saved: Option<SavedMode>,
    pending_mode: Option<String>,
    model: ModelState,
    /// What was last saved of the model.
    saved_model: SavedModel,
    /// What approving a plan returns to.
    before_plan: String,
    error: Option<ChatError>,
    pending: Vec<Pending>,
    /// Sent while Claude worked and not read yet: Claude Code keeps the queue,
    /// this copy outlives its process. And, `held`, what was lost with a
    /// process, or given back.
    queue: Vec<QueuedMessage>,
    /// Who waits for a message to be given back, by its id: told `true` when
    /// it was.
    taking_back: HashMap<String, mpsc::Sender<bool>>,
    process: Option<ChatProcess>,
    /// Tells callbacks of a replaced process apart.
    generation: u64,
    turns: u64,
    /// The user ended the turn: its failure is not an error.
    stopping: bool,
    /// It is a real stop, not a request the user has denied: what runs in the
    /// background ends too.
    stops_all: bool,
    /// Claude Code has not answered the interrupt yet: it ends whatever turn
    /// runs by then.
    interrupting: bool,
    limit: Option<Rejected>,
    /// The last message sent outside a turn, or read from `queue`; until it is
    /// `read` it may be waiting too. `None` once its turn is over.
    last: Option<Sent>,
    /// Those Claude read before `last` in the same turn.
    earlier: Vec<Sent>,
    /// Commands or agents go on after the turn.
    background: bool,
    /// It has a schedule, which lives only in its process.
    scheduled: bool,
    /// Allowed in this chat, for its next process.
    rules: Vec<String>,
    /// The process does not know that the user has logged in since.
    stale: bool,
    /// When something last happened.
    active: Instant,
    /// How the last turn ended, until the user looks at the chat.
    unseen: Option<ChatState>,
    /// The user was told about `unseen`.
    told: bool,
    /// Deleted: whoever still holds it may not start it again.
    deleted: bool,
}

/// Claude Code's name of a mode to the UI's; one the UI does not offer
/// becomes the strictest.
fn ui_mode(raw: &str) -> &str {
    match raw {
        "auto" | "plan" | "acceptEdits" => raw,
        _ => "manual",
    }
}

impl Chat {
    fn new(id: &str, key: &str, cwd: PathBuf, task_dir: &Path) -> Self {
        Chat {
            id: id.into(),
            key: key.into(),
            cwd,
            agent: None,
            told_start: false,
            turn: 1,
            heard: Vec::new(),
            running: HashMap::new(),
            ran: Vec::new(),
            ended: None,
            awaited: false,
            promised: false,
            issue: None,
            feed: Feed::new(task_dir),
            read: None,
            seq: 0,
            phase: Phase::Idle,
            mode: DEFAULT_MODE.into(),
            mode_since: 0,
            saved: None,
            pending_mode: None,
            model: ModelState::default(),
            saved_model: SavedModel::default(),
            before_plan: DEFAULT_MODE.into(),
            error: None,
            pending: Vec::new(),
            queue: Vec::new(),
            taking_back: HashMap::new(),
            process: None,
            generation: 0,
            turns: 0,
            stopping: false,
            stops_all: false,
            interrupting: false,
            limit: None,
            last: None,
            earlier: Vec::new(),
            background: false,
            scheduled: false,
            rules: Vec::new(),
            stale: false,
            active: Instant::now(),
            unseen: None,
            told: false,
            deleted: false,
        }
    }

    /// Makes it a chat of `agent`.
    fn assign(&mut self, agent: AgentChat) {
        if agent.access.is_fixed() {
            self.mode = READ_MODE.into();
            self.before_plan = READ_MODE.into();
        }
        self.agent = Some(agent);
    }

    /// What the agent may do is fixed for the chat's whole life.
    fn read_only(&self) -> bool {
        let agent = self.agent.as_ref();
        agent.is_some_and(|a| a.access.is_fixed())
    }

    fn state(&self) -> ChatState {
        // Background agents may ask outside a turn.
        if !self.pending.is_empty() {
            return ChatState::NeedsYou;
        }
        match self.phase {
            Phase::Turn => ChatState::Working,
            Phase::Failed => ChatState::Failed,
            Phase::Finished => ChatState::Finished,
            Phase::Idle => ChatState::NotRunning,
        }
    }

    /// Claude works or waits for the user.
    fn at_work(&self) -> bool {
        self.phase == Phase::Turn || !self.pending.is_empty()
    }

    /// What the chat is called until the index has it.
    fn first_message(&self) -> Option<String> {
        let mut sent = self.feed.items().iter().filter_map(|i| match i {
            Item::User { text, .. } => Some(text),
            _ => None,
        });
        let text = sent.next().or(self.queue.first().map(|q| &q.text))?;
        Some(text.chars().take(TITLE_MAX_CHARS).collect())
    }

    /// What the user has to know about.
    fn news(&self) -> Option<ChatState> {
        if self.pending.is_empty() {
            self.unseen
        } else {
            Some(ChatState::NeedsYou)
        }
    }

    fn meta(&self) -> ChatMeta {
        ChatMeta {
            state: self.state(),
            asks: self.pending.first().map(|p| p.asks),
            unseen: self.unseen.is_some(),
            mode: self.mode.clone(),
            read_only: self.read_only(),
            pending_mode: self.pending_mode.clone(),
            model: self.model.shown(&self.feed.reply),
            model_pending: self.model.is_pending(),
            context: self.feed.reply.tokens.map(|tokens| ContextUse {
                tokens,
                window: self.model.window(),
            }),
            error: self.error.clone(),
            queue: self.queue.clone(),
        }
    }

    /// Something a quit would interrupt or lose.
    fn unfinished(&self) -> bool {
        let unread = self.last.as_ref().is_some_and(|l| !l.read);
        self.at_work() || !self.queue.is_empty() || unread
    }

    /// Moves messages from the feed to the front of the queue. `held`: they
    /// did not reach Claude, and wait for the user.
    fn requeue(&mut self, messages: Vec<Sent>, held: bool) {
        for m in messages.into_iter().rev() {
            if self.feed.remove(&m.uuid) {
                // Places in the feed have changed: a number left out makes the
                // UI ask for all of it.
                self.seq += 1;
            }
            let (id, text) = (m.uuid, m.text);
            self.queue.insert(0, QueuedMessage { id, text, held });
        }
    }

    /// Claude Code no longer has the message: the user decides what to do
    /// with it, unless they were just taking it back.
    fn give_back(&mut self, id: &str) {
        if let Some(l) = self.last.take_if(|l| l.uuid == id && !l.read) {
            self.requeue(vec![l], true);
            return;
        }
        if let Some(asked) = self.taking_back.remove(id) {
            self.queue.retain(|q| q.id != id);
            let _ = asked.send(true);
        } else if let Some(q) = self.queue.iter_mut().find(|q| q.id == id) {
            q.held = true;
        }
    }

    /// Before a denial that ends the turn: else its end would start the waiting
    /// messages. An interrupt cancels them itself.
    fn cancel_waiting(&self, p: &ChatProcess) {
        let waiting = self.queue.iter().filter(|q| !q.held).map(|q| &q.id);
        let sent = self.last.iter().filter(|l| !l.read);
        for id in waiting.chain(sent.map(|l| &l.uuid)) {
            let _ = p.send(&process::cancel_message(id));
        }
    }

    /// Claude reads a message, in this turn or as the next one. Returns what
    /// is new in the feed.
    fn take(&mut self, id: &str) -> Option<Item> {
        if let Some(l) = self.last.as_mut().filter(|l| l.uuid == id) {
            l.read = true;
            self.begin_turn();
            self.heard.push(id.into());
            return None;
        }
        let at = self.queue.iter().position(|q| q.id == id)?;
        let QueuedMessage { id, text, .. } = self.queue.remove(at);
        if let Some(asked) = self.taking_back.remove(&id) {
            let _ = asked.send(false);
        }
        self.begin_turn();
        self.heard.push(id.clone());
        let read = Sent {
            uuid: id.clone(),
            text: text.clone(),
            read: true,
            queued: false,
        };
        match self.last.replace(read) {
            Some(l) if l.read => self.earlier.push(l),
            // Sent earlier and not read yet, such as a slash command: it goes
            // on waiting.
            Some(l) => self.requeue(vec![l], false),
            None => {}
        }
        Some(self.feed.put(Item::User { id, text }))
    }

    /// Does nothing during a turn.
    fn begin_turn(&mut self) {
        if self.phase == Phase::Turn {
            return;
        }
        self.phase = Phase::Turn;
        self.heard.clear();
        self.unseen = None;
        self.limit = None;
        // A stop that is still on its way ends this turn, not the one before.
        self.stopping = self.interrupting;
        self.stops_all = self.interrupting;
        if !self.interrupting {
            self.turns += 1;
        }
        self.error = None;
    }

    fn check_alive(&self) -> Result<(), ChatError> {
        if self.deleted {
            return Err(ChatError::new("gone", "Chat not found"));
        }
        Ok(())
    }

    /// Nothing was ever sent, here or elsewhere.
    fn is_draft(&self) -> bool {
        self.queue.is_empty() && self.read.is_none() && self.feed.items().is_empty()
    }

    fn enter_mode(&mut self, mode: &str) {
        if self.read_only() {
            return;
        }
        if mode == PLAN && self.mode != PLAN {
            self.before_plan = self.mode.clone();
        }
        self.mode = mode.to_string();
    }

    /// Switches the running process, or the next one to start. A waiting
    /// message may have started a turn already; the mode counts from there on.
    fn switch_mode(&mut self, mode: &str) {
        if self.mode == mode {
            return;
        }
        if let Some(p) = &self.process {
            // The id carries the way back in case Claude Code refuses.
            let id = format!("mode:{}:{}", self.mode, uuid::Uuid::new_v4());
            let _ = p.send(&process::set_mode(&id, mode));
        }
        self.enter_mode(mode);
    }

    /// To the process, if there is one: a request that is lost is not worth
    /// an error.
    fn tell(&self, requests: impl IntoIterator<Item = Value>) {
        if let Some(p) = &self.process {
            for r in requests {
                let _ = p.send(&r);
            }
        }
    }

    /// Closes the requests nobody will answer any more.
    fn close_requests(&mut self) -> Vec<Item> {
        let pending = std::mem::take(&mut self.pending);
        pending
            .iter()
            .filter_map(|p| self.feed.resolve(&p.item_id, None))
            .collect()
    }

    /// Ends the process, if any, and closes its requests. Join the handle to
    /// wait until nothing of it is left.
    fn drop_process(&mut self) -> (Vec<Item>, Option<JoinHandle<()>>) {
        self.generation += 1;
        self.model.stopped();
        self.interrupting = false;
        self.background = false;
        self.scheduled = false;
        self.stale = false;
        let ending = self.process.take().map(|p| p.end());
        let waiting: Vec<_> = self.queue.iter().map(|q| q.id.clone()).collect();
        for id in waiting {
            self.give_back(&id);
        }
        (self.close_requests(), ending)
    }

    /// The last message is in Claude Code's queue.
    fn last_waits(&self) -> bool {
        self.last.as_ref().is_some_and(|l| l.queued && !l.read)
    }

    /// A waiting message starts the next turn at once.
    fn goes_on(&self) -> bool {
        !self.waiting().is_empty()
    }

    /// The messages that start the next turn.
    fn waiting(&self) -> Vec<String> {
        let queued = self.queue.iter().filter(|q| !q.held).map(|q| &q.id);
        let last = self.last.iter().filter(|_| self.last_waits());
        queued.chain(last.map(|l| &l.uuid)).cloned().collect()
    }

    /// The number of the turn whose end the host is told now.
    fn close_turn(&mut self) -> u64 {
        self.turn += 1;
        self.turn - 1
    }

    /// Whether the chat loses nothing with its process: it is started again
    /// with the next message.
    fn rests(&self) -> bool {
        let Some(p) = &self.process else { return false };
        self.phase == Phase::Finished
            && !self.at_work()
            && !self.goes_on()
            && !self.background
            && !self.scheduled
            // Commands left running that Claude Code does not tell about.
            && proc::descendant_groups(p.pid() as i32).is_some_and(|g| g.is_empty())
    }

    /// The host waits for more: the rest of a turn, what comes of the background
    /// work, or the turn of a waiting message.
    fn owes_more(&self) -> bool {
        self.phase == Phase::Turn || self.is_awaited() || self.ended.is_some()
    }

    /// Between two turns, the host counts on another one.
    fn is_awaited(&self) -> bool {
        self.awaited || self.promised
    }

    /// Takes note of what ends with the process.
    fn note_ties(&mut self, v: &Value) {
        match (str_of(v, "type"), str_of(v, "subtype")) {
            (Some("system"), Some("background_tasks_changed")) => {
                let tasks = v.get("tasks").and_then(Value::as_array);
                self.background = tasks.is_some_and(|t| !t.is_empty());
                // When one ends, Claude soon starts a turn about it.
                self.active = Instant::now();
            }
            (Some("assistant"), _) => {
                let blocks = v.pointer("/message/content").and_then(Value::as_array);
                self.scheduled |= blocks
                    .into_iter()
                    .flatten()
                    .any(|b| str_of(b, "name").is_some_and(|n| SCHEDULING.contains(&n)));
            }
            _ => {}
        }
    }

    /// Which commands an agent that runs some has run. One refused has not, and
    /// one that went to the background tells nothing of how it ends.
    fn note_commands(&mut self, v: &Value) {
        let runs = self.agent.as_ref().map(|a| a.access) == Some(Access::Commands);
        if !runs || feed::of_subagent(v) {
            return;
        }
        let blocks = v.pointer("/message/content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            match str_of(block, "type") {
                Some("tool_use") if str_of(block, "name") == Some("Bash") => {
                    let Some(id) = str_of(block, "id") else {
                        continue;
                    };
                    // Claude Code takes a `cd` to where the shell is already out of
                    // the input, and tells what was asked for beside it.
                    let asked = v.get("wire_tool_inputs").and_then(|w| w.get(id));
                    let command = asked.and_then(|input| str_of(input, "command"));
                    let input = || {
                        block
                            .get("input")
                            .and_then(|input| str_of(input, "command"))
                    };
                    if let Some(command) = command.or_else(input) {
                        self.running.insert(id.into(), command.into());
                    }
                }
                Some("tool_result") => {
                    let id = str_of(block, "tool_use_id").unwrap_or_default();
                    let Some(command) = self.running.remove(id) else {
                        continue;
                    };
                    let failed = feed::flag(block, "is_error");
                    let text = block.get("content").map(plain_text).unwrap_or_default();
                    let ended = match failed {
                        true => text.starts_with("Exit code "),
                        false => v.pointer("/tool_use_result/backgroundTaskId").is_none(),
                    };
                    if ended {
                        let ok = !failed;
                        self.ran.push(Ran { command, ok });
                    }
                }
                _ => {}
            }
        }
    }

    /// Not `state()`: a background agent's request may still be open.
    fn how_ended(&self) -> Option<ChatState> {
        match self.phase {
            Phase::Failed => Some(ChatState::Failed),
            Phase::Finished => Some(ChatState::Finished),
            // The end of the process, not of a turn.
            Phase::Idle | Phase::Turn => None,
        }
    }

    fn end_turn(&mut self, phase: Phase) {
        self.end_turn_with(phase, "", 0);
    }

    /// `text` and `tokens` are of the turn that ends.
    fn end_turn_with(&mut self, phase: Phase, text: &str, tokens: u64) {
        if self.agent.is_some() && self.phase == Phase::Turn {
            let mut read = std::mem::take(&mut self.heard);
            self.running.clear();
            // Claude has answered it, whether it said so or not.
            let answered = |l: &&Sent| phase == Phase::Finished && !l.read && !l.queued;
            read.extend(self.last.iter().filter(answered).map(|l| l.uuid.clone()));
            // Only a good end waits for the next turn.
            let joined = self.ended.take().unwrap_or_default();
            let mut answers = joined.answers;
            answers.push(TurnAnswer {
                text: text.into(),
                read,
                ran: std::mem::take(&mut self.ran),
            });
            // `Idle`: cut off by a stop or a quit.
            let stopped = self.stopping || phase == Phase::Idle;
            let error = self.error.clone().filter(|_| phase == Phase::Failed);
            self.ended = Some(TurnEnd {
                chat: self.id.clone(),
                answers,
                error: error.filter(|_| !stopped),
                stopped,
                tokens: joined.tokens + tokens,
                background: self.background,
                ..TurnEnd::default()
            });
        } else if let Some(held) = &mut self.ended {
            held.stopped |= self.stopping;
        }
        self.phase = phase;
        let how = self.how_ended();
        if how.is_some() {
            // The pipeline tells about its agents' turns itself, and gives
            // back those that are not its own (`unheard`).
            let news = !self.stopping && !self.goes_on() && self.agent.is_none();
            self.unseen = how.filter(|_| news);
            self.told = false;
        }
        self.stopping = false;
        self.stops_all = false;
        if let Some(mode) = self.pending_mode.take() {
            self.switch_mode(&mode);
        }
        let requests = self.model.turn_ended(self.process.is_some());
        self.tell(requests);
    }
}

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

    /// Starts a turn; while Claude works, the message waits until it reads it.
    pub fn send(self: &Arc<Self>, id: &str, issue: &Issue, text: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        self.send_to(&chat, &mut lock(&chat), issue, text)?
            .arrived()
    }

    /// `send` for the pipeline: a chat that is not known as an agent's would be
    /// started as the user's own, with all that they may do. The end of the turn it
    /// answers with is told in any case, and says whether the message was read.
    pub fn send_to_agent(
        self: &Arc<Self>,
        id: &str,
        issue: &Issue,
        text: &str,
    ) -> Result<Taken, ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        c.check_alive()?;
        if c.agent.is_none() {
            return Err(lost_record());
        }
        let taken = self.send_to(&chat, &mut c, issue, text)?.taken;
        // Only a request is open: no turn runs whose end would tell.
        if c.at_work() && !c.told_start {
            c.promised = true;
            self.tell_turn(&mut c);
        }
        Ok(taken)
    }

    /// Sends the messages Claude Code gave back, in their order.
    pub fn send_held(self: &Arc<Self>, id: &str, issue: &Issue) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        while let Some(at) = c.queue.iter().position(|q| q.held) {
            let q = c.queue.remove(at);
            let sent = self.send_to(&chat, &mut c, issue, &q.text);
            if let Err(e) = sent.and_then(Sending::arrived) {
                c.queue.insert(at, q);
                return Err(e);
            }
            if c.phase == Phase::Failed {
                // The chat shows why, and offers to send this one again.
                break;
            }
        }
        Ok(())
    }

    /// Takes a waiting message out of the queue. Fails when Claude has read it.
    pub fn unqueue(&self, id: &str, message: &str) -> Result<(), ChatError> {
        let taken = || ChatError::new("taken", "Claude has already read this message");
        let chat = self.get(id)?;
        let answer = {
            let mut c = lock(&chat);
            let at = c.queue.iter().position(|q| q.id == message);
            let at = at.ok_or_else(taken)?;
            if c.queue[at].held {
                c.queue.remove(at);
                self.push(&mut c, Vec::new());
                return Ok(());
            }
            let p = c.process.as_ref().ok_or_else(taken)?;
            p.send(&process::cancel_message(message))
                .map_err(|e| ChatError::new("died", e))?;
            let (tx, rx) = mpsc::channel();
            c.taking_back.insert(message.to_string(), tx);
            rx
        };
        let given_back = answer.recv_timeout(UNQUEUE_TIMEOUT).or_else(|_| {
            // Whatever comes later is not for this call.
            lock(&chat).taking_back.remove(message);
            answer.try_recv()
        });
        match given_back {
            Ok(true) => Ok(()),
            Ok(false) => Err(taken()),
            Err(_) => Err(ChatError::new(
                "error",
                "Claude Code did not give the message back",
            )),
        }
    }

    fn send_to(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
        issue: &Issue,
        text: &str,
    ) -> Result<Sending, ChatError> {
        c.check_alive()?;
        if self.closed.load(Ordering::SeqCst) {
            // Not `died`, which would be tried again.
            return Err(ChatError::new("quitting", "jirmux is quitting"));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(ChatError::new("error", "The message is empty"));
        }
        let first = text.split_whitespace().next().unwrap_or("");
        if first
            .strip_prefix('/')
            .is_some_and(|c| NEW_SESSION.contains(&c))
        {
            return Err(ChatError::new(
                "new_chat",
                format!("{first} starts another session: start a new chat instead"),
            ));
        }
        if !self.writable(c) {
            return Err(ChatError::new(
                "folder",
                "The chat's folder has been deleted",
            ));
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        // A start that fails ends the turn before this returns.
        let taken = Taken {
            message: uuid.clone(),
            turn: c.turn,
        };
        if c.at_work() {
            let p = c.process.as_ref();
            let p = p.ok_or_else(|| ChatError::new("busy", "Claude is still working"))?;
            if let Err(e) = p.send(&process::user_message(&uuid, text)) {
                let lost = Some(died(e));
                return Ok(Sending { taken, lost });
            }
            c.queue.push(QueuedMessage {
                id: uuid,
                text: text.into(),
                held: false,
            });
            self.push(c, Vec::new());
            return Ok(Sending { taken, lost: None });
        }
        if c.stale {
            self.end_process(c);
        }
        self.reload(c);
        if let Some(l) = c.last.take_if(|l| !l.read) {
            // Its turn is over, but Claude never said it read it.
            let held = !l.queued;
            c.requeue(vec![l], held);
        }
        // From here on the feed is ahead of the transcript.
        c.read = None;
        c.issue = Some(issue.clone());
        let item = c.feed.put(Item::User {
            id: uuid.clone(),
            text: text.into(),
        });
        c.last = Some(Sent {
            uuid,
            text: text.into(),
            read: false,
            queued: false,
        });
        self.start_turn(chat, c, vec![item]);
        Ok(Sending { taken, lost: None })
    }

    /// Sends `last`, starting the process when there is none.
    fn start_turn(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
        items: Vec<Item>,
    ) {
        // An interrupt sent before the message does not concern its turn.
        c.interrupting = false;
        c.begin_turn();
        self.push(c, items);
        if let Err(e) = self.deliver(chat, c) {
            self.fail(c, e);
        }
    }

    fn deliver(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
    ) -> Result<(), ChatError> {
        let Some(Sent { uuid, text, .. }) = c.last.clone() else {
            return Ok(());
        };
        let message = process::user_message(&uuid, &text);
        if let Some(p) = &c.process {
            if p.send(&message).is_ok() {
                return Ok(());
            }
            // It died between turns.
            let message = c.last.take();
            self.end_process(c);
            c.last = message;
        }
        let issue = c.issue.clone().unwrap_or_default();
        if c.cwd == self.host.task_dir(&c.key) {
            std::fs::create_dir_all(&c.cwd)
                .map_err(|e| ChatError::new("folder", format!("{}: {e}", c.cwd.display())))?;
        }
        let launch = self.host.launch(&c.id, c.agent.as_ref(), &issue, &c.cwd)?;
        let spec = ChatSpec {
            bin: launch.bin,
            cwd: c.cwd.clone(),
            env: launch.env,
            id: c.id.clone(),
            resume: self.host.transcript(&c.id, &c.cwd).is_some(),
            mode: c.mode.clone(),
            model: c.model.choice().clone(),
            rules: c.rules.clone(),
            context: launch.context,
            agent: launch.agent,
        };
        let cron = spec.resume && uses(&self.transcript_text(c), CRON);
        c.generation += 1;
        let generation = c.generation;
        let (line_to, exit_to) = (
            (Arc::downgrade(self), Arc::downgrade(chat)),
            (Arc::downgrade(self), Arc::downgrade(chat)),
        );
        let p = ChatProcess::spawn(
            spec,
            move |v| {
                if let (Some(m), Some(chat)) = (line_to.0.upgrade(), line_to.1.upgrade()) {
                    let mut c = lock(&chat);
                    if c.generation == generation {
                        m.on_line(&mut c, &v);
                    }
                }
            },
            move |stderr| {
                if let (Some(m), Some(chat)) = (exit_to.0.upgrade(), exit_to.1.upgrade()) {
                    let mut c = lock(&chat);
                    if c.generation == generation {
                        m.on_exit(&mut c, stderr);
                    }
                }
            },
        )
        .map_err(|e| ChatError::new("error", e))?;
        // Before the message: during a turn it may be answered late.
        c.process = Some(p);
        c.scheduled = cron;
        let request = c.model.started();
        c.tell(request);
        let p = c.process.as_ref().expect("just set");
        p.send(&message).map_err(|e| ChatError::new("died", e))?;
        Ok(())
    }

    fn fail(&self, c: &mut Chat, e: ChatError) {
        c.error = Some(e);
        c.end_turn(Phase::Failed);
        let items = self.end_process(c);
        self.push(c, items);
    }

    fn on_line(&self, c: &mut Chat, v: &Value) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let before = c.meta();
        let mut items = Vec::new();
        if c.owes_more() {
            // For `quiet_for`: also what changes nothing on screen.
            c.active = Instant::now();
        }
        c.note_ties(v);
        c.note_commands(v);
        match kind {
            "control_request" => items.extend(self.on_request(c, v)),
            "control_cancel_request" => {
                let id = v.get("request_id").and_then(Value::as_str);
                if let Some(i) = c.pending.iter().position(|p| Some(&*p.request_id) == id) {
                    let p = c.pending.remove(i);
                    items.extend(c.feed.resolve(&p.item_id, None));
                }
            }
            "control_response" => {
                let r = v.get("response").unwrap_or(&Value::Null);
                let text = |k: &str| r.get(k).and_then(Value::as_str);
                if text("subtype") == Some("error")
                    && let Some(old) = text("request_id").and_then(|i| i.strip_prefix("mode:"))
                {
                    if !c.read_only() {
                        c.mode = old.split(':').next().unwrap_or(DEFAULT_MODE).into();
                    }
                    let why = text("error").unwrap_or("The mode was refused");
                    c.error = Some(ChatError::new("error", why));
                } else if let Some(id) = text("request_id") {
                    let answered = c.model.answered(id, r);
                    c.tell(answered.next);
                    if let Some(tokens) = answered.tokens {
                        c.feed.reply.tokens = Some(tokens);
                    }
                    if let Some(why) = answered.error {
                        c.error = Some(ChatError::new("error", why));
                    }
                }
                if text("request_id").is_some_and(|i| i.starts_with("stop:")) {
                    c.interrupting = false;
                }
                if let Some(id) = text("request_id").and_then(|i| i.strip_prefix("cancel:")) {
                    if r.pointer("/response/cancelled") == Some(&Value::Bool(true)) {
                        c.give_back(id);
                    } else if let Some(asked) = c.taking_back.remove(id) {
                        let _ = asked.send(false);
                    }
                }
            }
            "rate_limit_event" => {
                if let Some(limits) = account::event_limits(v) {
                    self.host.limits(limits);
                }
                c.limit = account::rejected(v).or(c.limit.take());
            }
            "result" => {
                let picked = c.model.is_pending();
                let stops_all = c.stops_all;
                items.extend(self.on_result(c, v));
                if stops_all && c.agent.is_some() && c.background {
                    // The interrupt has ended the turn alone.
                    items.extend(self.end_process(c));
                    c.end_turn(Phase::Idle);
                }
                if picked {
                    // The turn's answers are older than the choice.
                    let len = self.transcript_len(c);
                    c.model.settle(len);
                }
                c.tell(c.model.after_turn());
            }
            "command_lifecycle" => {
                let text = |k: &str| v.get(k).and_then(Value::as_str);
                match (text("state"), text("command_uuid")) {
                    (Some("started"), Some(id)) => items.extend(c.take(id)),
                    (Some("cancelled"), Some(id)) => c.give_back(id),
                    (Some("queued"), Some(id)) => {
                        if let Some(l) = c.last.as_mut().filter(|l| l.uuid == id) {
                            l.queued = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                if kind == "system"
                    && let Some(m) = v.get("permissionMode").and_then(Value::as_str)
                    && v.get("subtype").and_then(Value::as_str) == Some("status")
                {
                    c.enter_mode(ui_mode(m));
                }
                // Claude may go on by itself, e.g. when a background command ends.
                let starts = v.pointer("/event/type").and_then(Value::as_str);
                if starts == Some("message_start") {
                    c.begin_turn();
                }
                items.extend(c.feed.apply(v, Instant::now()));
            }
        }
        if !items.is_empty() || c.meta() != before {
            self.push(c, items);
        }
        self.tell_turn(c);
    }

    fn on_request(&self, c: &mut Chat, v: &Value) -> Option<Item> {
        let request_id = v.get("request_id")?.as_str()?.to_string();
        let r = v.get("request")?;
        let text = |k: &str| r.get(k).and_then(Value::as_str);
        if text("subtype") != Some("can_use_tool") {
            // Unanswered, it would hang the turn.
            if let Some(p) = &c.process {
                let _ = p.send(&process::refuse(&request_id));
            }
            return None;
        }
        let input = r.get("input").cloned().unwrap_or(Value::Null);
        // Nothing may widen what a chat that only reads may do.
        let suggested = r.get("permission_suggestions").filter(|_| !c.read_only());
        let rules = process::chat_rules(suggested);
        let item = c.feed.open_request(
            text("tool_use_id").unwrap_or(&request_id),
            text("tool_name").unwrap_or("a tool"),
            &input,
            text("description"),
            process::rule_texts(&rules),
        );
        let asks = match &item {
            Item::Request { request, .. } => match request {
                Request::Permission { .. } => Ask::Permission,
                Request::Questions { .. } => Ask::Question,
                Request::Plan { .. } => Ask::Plan,
            },
            _ => Ask::Permission,
        };
        c.pending.push(Pending {
            request_id,
            item_id: item.id().to_string(),
            asks,
            input,
            by_agent: text("agent_id").is_some(),
            rules,
            told: false,
        });
        Some(item)
    }

    fn on_result(&self, c: &mut Chat, v: &Value) -> Vec<Item> {
        let failed = v.get("is_error").and_then(Value::as_bool) == Some(true) && !c.stopping;
        // A stop ends everything. Otherwise requests of background agents
        // stay open: Claude still waits for them.
        let closed = if c.stopping {
            c.close_requests()
        } else {
            Vec::new()
        };
        // Claude had the messages of this turn, written down or not.
        c.earlier.clear();
        // One it never said it read may still be lost, as when it could not
        // resume the chat.
        c.last.take_if(|l| l.read);
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        let answer = text("result").unwrap_or_default();
        let (read, written) = v.get("usage").map_or((0, 0), usage);
        let tokens = read + written;
        if !failed {
            c.stale = false;
            c.end_turn_with(Phase::Finished, answer, tokens);
            return closed;
        }
        let mut e = ChatError::new(
            "error",
            text("result")
                .filter(|t| !t.is_empty())
                .or(text("subtype"))
                .unwrap_or("Claude Code reported an error"),
        );
        if text("api_error") == Some("no_credential") {
            e.code = "auth".into();
            c.stale = true;
        } else if let Some(Rejected { resets_at, kind }) = c.limit.clone() {
            e.code = "limit".into();
            e.resets_at = resets_at;
            e.limit = kind;
        }
        c.error = Some(e);
        c.end_turn_with(Phase::Failed, answer, tokens);
        closed
    }

    fn on_exit(&self, c: &mut Chat, stderr: Option<String>) {
        // The next turn was to bring the news; now it will not come.
        let untold = c.how_ended().filter(|_| c.goes_on() && c.agent.is_none());
        let died = died(stderr.unwrap_or_else(|| "claude exited".into()));
        let items = self.end_process(c);
        if c.phase == Phase::Turn && !c.stopping {
            c.error = Some(died.clone());
            c.end_turn(Phase::Failed);
        } else if c.phase != Phase::Failed {
            c.end_turn(Phase::Idle);
        }
        if untold.is_some() && c.unseen.is_none() {
            c.unseen = untold;
            c.told = false;
        }
        // From here on others may record modes and models.
        self.settle(c);
        self.push(c, items);
        self.tell_no_turn(c, Some(died));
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
