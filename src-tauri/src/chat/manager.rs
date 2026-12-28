//! The chats: their state, feed, open requests and processes. The UI gets a
//! snapshot and then numbered updates; everything about a running chat lives
//! here, so it goes on when its page is closed.

use super::account::{self, Limits};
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

/// The limit that has refused the turn, as far as Claude Code told.
#[derive(Clone)]
struct Rejected {
    resets_at: Option<i64>,
    kind: Option<String>,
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
         a pipeline waits for it, Try again there starts a new one",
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
                let info = v.get("rate_limit_info").unwrap_or(&Value::Null);
                if str_of(info, "status") == Some("rejected") {
                    c.limit = Some(Rejected {
                        resets_at: info.get("resetsAt").and_then(Value::as_i64),
                        kind: str_of(info, "rateLimitType").map(String::from),
                    });
                }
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
mod tests {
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
        let polite =
            r#"while read -r l; do rec "$l"; case "$l" in *interrupt*) stopped;; esac; done"#;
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
        let f =
            fx(r#"read -r l; rec "$l"; set -m; sleep 60 & echo $! > "$OUT/child"; ok; read -r l"#);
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
            format!(
                r#"echo '{{"type":"system","subtype":"background_tasks_changed","tasks":[{t}]}}'"#
            )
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
read -r l; uuid_of "$l" uuid; life $u started; read -r l; uuid_of "$l" uuid
touch "$OUT/ready"; read -r l; ok; life $u started; sleep 30"#,
            queue_lib()
        ));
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
                f.m.quiet_for(&id).is_some_and(|q| {
                    q.beside_work == beside_work && q.time > Duration::from_millis(50)
                })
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
}
