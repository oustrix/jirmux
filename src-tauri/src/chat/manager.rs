//! The chats: their state, feed, open requests and processes. The UI gets a
//! snapshot and then numbered updates; everything about a running chat lives
//! here, so it goes on when its page is closed.

use super::account::{self, Limits};
use super::context::ChatContext;
use super::feed::{self, ActionOutput, Feed, Item, Request, str_of};
use super::model::{ContextUse, ModelChoice, SavedModel};
use super::modes::SavedMode;
use super::process::{self, ChatProcess, ChatSpec};
use crate::config::lock;
use crate::jira::Issue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use ts_rs::TS;

const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const TITLE_MAX_CHARS: usize = 200;

pub const DEFAULT_MODE: &str = "auto";
const PLAN: &str = "plan";

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatState {
    NotRunning,
    Finished,
    Failed,
    Working,
    NeedsYou,
}

/// `code`: `not_found`, `auth`, `limit`, `died`, `folder`, `busy`, `empty`,
/// `unsent`, `new_chat`, `gone` or `error`.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ChatError {
    pub code: String,
    pub message: String,
    /// Unix seconds, with `limit`.
    #[ts(type = "number | null")]
    pub resets_at: Option<i64>,
}

impl ChatError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        ChatError {
            code: code.into(),
            message: message.into(),
            resets_at: None,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ChatMeta {
    pub state: ChatState,
    /// `auto`, `manual`, `acceptEdits` or `plan`.
    pub mode: String,
    /// Chosen during a turn, applied when it ends.
    pub pending_mode: Option<String>,
    /// What answers now, or will after this turn.
    pub model: ModelChoice,
    /// Chosen during a turn, applied when it ends.
    pub model_pending: bool,
    pub context: Option<ContextUse>,
    pub error: Option<ChatError>,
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

/// A task with a chat that works or waits for the user.
#[derive(Serialize, Clone, Debug, TS)]
#[ts(export)]
pub struct LiveTask {
    pub issue: Issue,
    pub state: ChatState,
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
}

/// The rest of the app, as the chats see it.
pub trait Host: Send + Sync + 'static {
    fn known(&self, id: &str) -> Option<Known>;
    /// The transcript, if it exists.
    fn transcript(&self, id: &str, cwd: &Path) -> Option<PathBuf>;
    fn task_dir(&self, key: &str) -> PathBuf;
    fn launch(&self, issue: &Issue, cwd: &Path) -> Result<Launch, ChatError>;
    fn saved_mode(&self, id: &str) -> Option<SavedMode>;
    fn save_mode(&self, id: &str, mode: &SavedMode);
    fn saved_model(&self, id: &str) -> Option<SavedModel>;
    fn save_model(&self, id: &str, model: &SavedModel);
    /// A turn told how much of the account's limits is used.
    fn limits(&self, limits: Limits);
    /// From now on the chat is not `known`.
    fn hide(&self, id: &str) -> Result<(), ChatError>;
    fn emit(&self, update: &ChatUpdate);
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
    input: Value,
    /// What "Allow in this chat" sends.
    rules: Vec<Value>,
}

/// A `set_model` Claude Code has not answered yet.
struct Switching {
    request_id: String,
    /// The models to go back to when it is refused.
    choice: Option<String>,
    live: Option<String>,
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
    /// What the user chose for this chat; the rest is up to their settings.
    choice: ModelChoice,
    pending_model: Option<ModelChoice>,
    /// What the process really runs, once it told.
    live: Option<ModelChoice>,
    switching: Option<Switching>,
    /// Counts the choices: what was asked before one is out of date.
    choices: u64,
    /// The size of the context window.
    window: Option<u64>,
    /// Models recorded before this byte of the transcript are older than
    /// `choice`.
    model_since: u64,
    saved_model: Option<SavedModel>,
    /// What approving a plan returns to.
    before_plan: String,
    error: Option<ChatError>,
    pending: Vec<Pending>,
    process: Option<ChatProcess>,
    /// Tells callbacks of a replaced process apart.
    generation: u64,
    turns: u64,
    /// The user ended the turn: its failure is not an error.
    stopping: bool,
    limit: Option<Option<i64>>,
    /// The last message sent from here: record id and text.
    last: Option<(String, String)>,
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
            issue: None,
            feed: Feed::new(task_dir),
            read: None,
            seq: 0,
            phase: Phase::Idle,
            mode: DEFAULT_MODE.into(),
            mode_since: 0,
            saved: None,
            pending_mode: None,
            choice: ModelChoice::default(),
            pending_model: None,
            live: None,
            switching: None,
            choices: 0,
            window: None,
            model_since: 0,
            saved_model: None,
            before_plan: DEFAULT_MODE.into(),
            error: None,
            pending: Vec::new(),
            process: None,
            generation: 0,
            turns: 0,
            stopping: false,
            limit: None,
            last: None,
            deleted: false,
        }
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

    fn meta(&self) -> ChatMeta {
        ChatMeta {
            state: self.state(),
            mode: self.mode.clone(),
            pending_mode: self.pending_mode.clone(),
            model: self.model(),
            model_pending: self.pending_model.is_some(),
            context: self.feed.reply.tokens.map(|tokens| ContextUse {
                tokens,
                window: self.window,
            }),
            error: self.error.clone(),
        }
    }

    fn check_alive(&self) -> Result<(), ChatError> {
        if self.deleted {
            return Err(ChatError::new("gone", "Chat not found"));
        }
        Ok(())
    }

    /// Nothing was ever sent, here or elsewhere.
    fn is_draft(&self) -> bool {
        self.last.is_none() && self.read.is_none() && self.feed.items().is_empty()
    }

    fn enter_mode(&mut self, mode: &str) {
        if mode == PLAN && self.mode != PLAN {
            self.before_plan = self.mode.clone();
        }
        self.mode = mode.to_string();
    }

    /// Switches a process that is between turns, or the next one to start.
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

    fn model(&self) -> ModelChoice {
        let now = match &self.live {
            Some(live) => live.clone().or(self.choice.clone()),
            None => {
                let reply = &self.feed.reply;
                self.choice.clone().or(ModelChoice {
                    model: reply.model.clone(),
                    effort: reply.effort.clone(),
                })
            }
        };
        self.pending_model.clone().unwrap_or_default().or(now)
    }

    /// Switches a process that is between turns, or the next one to start.
    fn switch_model(&mut self, want: ModelChoice) {
        let old = std::mem::replace(&mut self.choice, want.clone());
        self.choices += 1;
        if self.phase != Phase::Failed {
            // A refusal of the model before.
            self.error = None;
        }
        let Some(p) = &self.process else { return };
        let before = self.live.clone();
        let mut live = before.clone().unwrap_or_default();
        if want.effort != old.effort
            && let Some(effort) = &want.effort
        {
            let id = format!("effort:{}", uuid::Uuid::new_v4());
            let _ = p.send(&process::set_effort(&id, effort));
            live.effort = want.effort.clone();
        }
        if want.model != old.model
            && let Some(model) = &want.model
        {
            let request_id = format!("model:{}", uuid::Uuid::new_v4());
            let _ = p.send(&process::set_model(&request_id, model));
            live.model = want.model.clone();
            self.switching = Some(Switching {
                request_id,
                choice: old.model,
                live: before.and_then(|l| l.model),
            });
        }
        self.live = Some(live);
    }

    /// Asks the process what it runs. `ours`: only a choice made here may
    /// have changed it.
    fn ask_model(&self, ours: bool) {
        if let Some(p) = &self.process {
            let who = if ours { "ours" } else { "any" };
            let id = format!("settings:{who}:{}", self.choices);
            let _ = p.send(&process::ask(&id, "get_settings"));
        }
    }

    fn ask_context(&self) {
        if let Some(p) = &self.process {
            let _ = p.send(&process::ask("context", "get_context_usage"));
        }
    }

    fn on_model_answer(&mut self, id: &str, r: &Value) {
        let refused = str_of(r, "subtype") == Some("error");
        if refused && (id.starts_with("model:") || id.starts_with("effort:")) {
            let why = str_of(r, "error").unwrap_or("The model was refused");
            self.error = Some(ChatError::new("error", why));
        }
        let answer = r.get("response").unwrap_or(&Value::Null);
        if id.starts_with("model:") {
            // A later choice waits for its own answer.
            let Some(s) = self.switching.take_if(|s| s.request_id == id) else {
                return;
            };
            let live = self.live.get_or_insert_default();
            if refused {
                self.choice.model = s.choice;
                live.model = s.live;
            } else if let Some(m) = str_of(answer, "model") {
                live.model = Some(m.into());
            }
            self.choices += 1;
            self.ask_model(true);
            self.ask_context();
        } else if id.starts_with("effort:") {
            if refused {
                self.choice.effort = None;
                self.ask_model(true);
            }
        } else if let Some(asked) = id.strip_prefix("settings:") {
            let Some((who, at)) = asked.split_once(':') else {
                return;
            };
            let Some(applied) = answer.get("applied") else {
                return;
            };
            if self.switching.is_some() || at != self.choices.to_string() {
                return;
            }
            let applied = ModelChoice {
                model: str_of(applied, "model").map(String::from),
                effort: str_of(applied, "effort").map(String::from),
            };
            // `/model` or `/effort` typed as a message.
            if let (Some(live), "any") = (&self.live, who) {
                if live.model != applied.model {
                    self.choice.model = applied.model.clone();
                }
                if live.effort != applied.effort {
                    self.choice.effort = applied.effort.clone();
                }
            }
            self.live = Some(applied);
        } else if id == "context" {
            let count = |k: &str| answer.get(k).and_then(Value::as_u64);
            if let Some(tokens) = count("totalTokens") {
                self.feed.reply.tokens = Some(tokens);
                self.window = count("rawMaxTokens").or(count("maxTokens"));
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
        self.live = None;
        self.switching = None;
        let ending = self.process.take().map(|p| p.end());
        (self.close_requests(), ending)
    }

    fn end_turn(&mut self, phase: Phase) {
        self.phase = phase;
        self.stopping = false;
        if let Some(mode) = self.pending_mode.take() {
            self.switch_mode(&mode);
        }
        if let Some(want) = self.pending_model.take() {
            self.switch_model(want);
        }
    }
}

/// Waits for a process that was told to end.
fn wait(ending: Option<JoinHandle<()>>) {
    if let Some(h) = ending {
        let _ = h.join();
    }
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let m = path.metadata().ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub struct Manager {
    host: Arc<dyn Host>,
    chats: Mutex<HashMap<String, Arc<Mutex<Chat>>>>,
    stop_timeout: Duration,
}

impl Manager {
    pub fn new(host: Arc<dyn Host>) -> Self {
        Self::with_stop_timeout(host, STOP_TIMEOUT)
    }

    fn with_stop_timeout(host: Arc<dyn Host>, stop_timeout: Duration) -> Self {
        Manager {
            host,
            chats: Mutex::default(),
            stop_timeout,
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
        if let Some(saved) = self.host.saved_mode(id) {
            chat.mode = saved.mode.clone();
            chat.before_plan = saved.before_plan.clone();
            chat.mode_since = saved.since;
            chat.saved = Some(saved);
        }
        if let Some(saved) = self.host.saved_model(id) {
            chat.choice = saved.choice.clone();
            chat.window = saved.window;
            chat.model_since = saved.since;
            chat.saved_model = Some(saved);
        }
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

    /// Keeps the mode on disk when it changed: Claude Code records a mode
    /// only with the next message.
    fn save_mode(&self, c: &mut Chat) {
        let mode = c.pending_mode.clone().unwrap_or_else(|| c.mode.clone());
        // A pending Plan is made from the mode now.
        let before_plan = if mode == PLAN && c.mode != PLAN {
            c.mode.clone()
        } else {
            c.before_plan.clone()
        };
        let saved = SavedMode {
            mode,
            before_plan,
            since: c.mode_since,
        };
        if c.saved.as_ref() != Some(&saved) {
            self.host.save_mode(&c.id, &saved);
            c.saved = Some(saved);
        }
    }

    /// The same as `chose_mode`, for a process that is gone: the mode and the
    /// model in memory are the newest.
    fn settle(&self, c: &mut Chat) {
        self.chose_mode(c);
        c.model_since = c.mode_since;
        self.save_model(c);
    }

    fn save_model(&self, c: &mut Chat) {
        let saved = SavedModel {
            choice: c.pending_model.clone().unwrap_or_else(|| c.choice.clone()),
            window: c.window,
            since: c.model_since,
        };
        if c.saved_model.as_ref().unwrap_or(&SavedModel::default()) != &saved {
            self.host.save_model(&c.id, &saved);
            c.saved_model = Some(saved);
        }
    }

    /// Whether Claude Code wrote down the last message sent from here.
    fn is_recorded(&self, c: &Chat) -> bool {
        let Some((uuid, _)) = &c.last else {
            return true;
        };
        self.host
            .transcript(&c.id, &c.cwd)
            .and_then(|p| std::fs::read(p).ok())
            .is_some_and(|b| String::from_utf8_lossy(&b).contains(&format!("\"uuid\":\"{uuid}\"")))
    }

    /// Reads the transcript again if it changed. Not while there is a process,
    /// nor when a message was lost: then the feed is ahead of the file.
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
        if !self.is_recorded(c) {
            return;
        }
        if c.mode_since > stamp.1 {
            // Written anew.
            c.mode_since = 0;
        }
        if c.model_since > stamp.1 {
            c.model_since = 0;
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
        // Chosen elsewhere: the chat goes on with it.
        let reply = &c.feed.reply;
        if reply.at > c.model_since && reply.model.is_some() {
            c.choice = ModelChoice {
                model: reply.model.clone(),
                effort: reply.effort.clone(),
            };
            c.model_since = reply.at;
        }
    }

    /// Takes over the mode the chat was given elsewhere.
    fn adopt_mode(&self, c: &mut Chat) {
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
            let draft =
                c.key == key && c.is_draft() && self.host.transcript(&c.id, &c.cwd).is_none();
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

    /// Chats of a task: new ones the index does not have yet, then `indexed`.
    pub fn list(&self, key: &str, indexed: Vec<ChatSummary>) -> Vec<ChatSummary> {
        let mut indexed = indexed;
        let mut out = Vec::new();
        for chat in self.all() {
            let c = lock(&chat);
            if let Some(s) = indexed.iter_mut().find(|s| s.id == c.id) {
                s.state = c.state();
            } else if c.key == key {
                let mut texts = c.feed.items().iter().filter_map(|i| match i {
                    Item::User { text, .. } => Some(text),
                    _ => None,
                });
                let title = texts.next();
                out.push(ChatSummary {
                    id: c.id.clone(),
                    title: title.map(|t| t.chars().take(TITLE_MAX_CHARS).collect()),
                    last_activity: None,
                    user_messages: title.map_or(0, |_| 1) + texts.count() as u32,
                    state: c.state(),
                });
            }
        }
        // Untouched drafts on top, then a stable order.
        out.sort_by(|a, b| (a.user_messages, &a.id).cmp(&(b.user_messages, &b.id)));
        out.extend(indexed);
        out
    }

    pub fn send(self: &Arc<Self>, id: &str, issue: &Issue, text: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        c.check_alive()?;
        if c.at_work() {
            return Err(ChatError::new("busy", "Claude is still working"));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(ChatError::new("error", "The message is empty"));
        }
        // They go on in another session, which this chat would lose track of.
        let first = text.split_whitespace().next().unwrap_or("");
        if ["/clear", "/reset", "/new"].contains(&first) {
            return Err(ChatError::new(
                "new_chat",
                format!("{first} starts another session: start a new chat instead"),
            ));
        }
        if !self.writable(&c) {
            return Err(ChatError::new(
                "folder",
                "The chat's folder has been deleted",
            ));
        }
        if c.process.is_none() && !self.is_recorded(&c) {
            return Err(ChatError::new(
                "unsent",
                "The last message did not reach Claude: try again first",
            ));
        }
        self.reload(&mut c);
        // From here on the feed is ahead of the transcript.
        c.read = None;
        c.issue = Some(issue.clone());
        let uuid = uuid::Uuid::new_v4().to_string();
        let item = c.feed.put(Item::User {
            id: uuid.clone(),
            text: text.into(),
        });
        c.last = Some((uuid, text.into()));
        self.start_turn(&chat, &mut c, vec![item]);
        Ok(())
    }

    /// Sends `last`, starting the process when there is none.
    fn start_turn(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
        items: Vec<Item>,
    ) {
        c.phase = Phase::Turn;
        c.turns += 1;
        c.error = None;
        c.limit = None;
        c.stopping = false;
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
        let Some((uuid, text)) = c.last.clone() else {
            return Ok(());
        };
        let message = process::user_message(&uuid, &text);
        if let Some(p) = &c.process {
            if p.send(&message).is_ok() {
                return Ok(());
            }
            // It died between turns.
            let (_, ending) = c.drop_process();
            wait(ending);
        }
        let issue = c.issue.clone().unwrap_or_default();
        if c.cwd == self.host.task_dir(&c.key) {
            std::fs::create_dir_all(&c.cwd)
                .map_err(|e| ChatError::new("folder", format!("{}: {e}", c.cwd.display())))?;
        }
        let launch = self.host.launch(&issue, &c.cwd)?;
        let spec = ChatSpec {
            bin: launch.bin,
            cwd: c.cwd.clone(),
            env: launch.env,
            id: c.id.clone(),
            resume: self.host.transcript(&c.id, &c.cwd).is_some(),
            mode: c.mode.clone(),
            model: c.choice.clone(),
            context: launch.context,
        };
        c.generation += 1;
        let generation = c.generation;
        let (line_to, exit_to) = (
            (Arc::downgrade(self), Arc::downgrade(chat)),
            (Arc::downgrade(self), Arc::downgrade(chat)),
        );
        let p = ChatProcess::spawn(
            &spec,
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
        c.ask_model(true);
        let p = c.process.as_ref().expect("just set");
        p.send(&message).map_err(|e| ChatError::new("died", e))?;
        Ok(())
    }

    fn fail(&self, c: &mut Chat, e: ChatError) {
        c.error = Some(e);
        c.end_turn(Phase::Failed);
        let (items, _) = c.drop_process();
        self.push(c, items);
    }

    fn on_line(&self, c: &mut Chat, v: &Value) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let before = c.meta();
        let mut items = Vec::new();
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
                    c.mode = old.split(':').next().unwrap_or(DEFAULT_MODE).into();
                    let why = text("error").unwrap_or("The mode was refused");
                    c.error = Some(ChatError::new("error", why));
                } else if let Some(id) = text("request_id") {
                    c.on_model_answer(id, r);
                }
            }
            "rate_limit_event" => {
                if let Some(limits) = account::event_limits(v) {
                    self.host.limits(limits);
                }
                if v.pointer("/rate_limit_info/status").and_then(Value::as_str) == Some("rejected")
                {
                    let at = v.pointer("/rate_limit_info/resetsAt");
                    c.limit = Some(at.and_then(Value::as_i64));
                }
            }
            "result" => {
                items.extend(self.on_result(c, v));
                c.ask_model(false);
                c.ask_context();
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
                if starts == Some("message_start") && c.phase != Phase::Turn {
                    c.phase = Phase::Turn;
                    c.turns += 1;
                    c.stopping = false;
                    c.error = None;
                }
                items.extend(c.feed.apply(v, Instant::now()));
            }
        }
        if !items.is_empty() || c.meta() != before {
            self.push(c, items);
        }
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
        let rules = process::chat_rules(r.get("permission_suggestions"));
        let item = c.feed.open_request(
            text("tool_use_id").unwrap_or(&request_id),
            text("tool_name").unwrap_or("a tool"),
            &input,
            text("description"),
            process::rule_texts(&rules),
        );
        c.pending.push(Pending {
            request_id,
            item_id: item.id().to_string(),
            input,
            rules,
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
        if !failed {
            c.end_turn(Phase::Finished);
            return closed;
        }
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        let mut e = ChatError::new(
            "error",
            text("result")
                .filter(|t| !t.is_empty())
                .or(text("subtype"))
                .unwrap_or("Claude Code reported an error"),
        );
        if text("api_error") == Some("no_credential") {
            e.code = "auth".into();
        } else if let Some(resets_at) = c.limit {
            e.code = "limit".into();
            e.resets_at = resets_at;
        }
        c.error = Some(e);
        c.end_turn(Phase::Failed);
        closed
    }

    fn on_exit(&self, c: &mut Chat, stderr: Option<String>) {
        let (items, _) = c.drop_process();
        if c.phase == Phase::Turn && !c.stopping {
            let why = stderr.unwrap_or_else(|| "claude exited".into());
            c.error = Some(ChatError::new("died", why));
            c.end_turn(Phase::Failed);
        } else if c.phase != Phase::Failed && !self.is_recorded(c) {
            // Stopped before it took the message: Try again sends it.
            c.error = Some(ChatError::new("unsent", "The message did not reach Claude"));
            c.end_turn(Phase::Failed);
        } else if c.phase != Phase::Failed {
            c.end_turn(Phase::Idle);
        }
        // From here on others may record modes and models.
        self.settle(c);
        self.push(c, items);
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
            rules,
            ..
        } = c.pending[at].clone();
        // Denying ends the turn: its failure is expected.
        let denied = matches!(answer, Answer::Deny);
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
        c.process
            .as_ref()
            .ok_or_else(gone)?
            .send(&reply)
            .map_err(|e| ChatError::new("died", e))?;
        c.pending.remove(at);
        c.stopping |= denied;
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
        let chosen = c.pending_model.clone().unwrap_or_else(|| c.choice.clone());
        let want = want.or(chosen);
        if c.phase == Phase::Turn {
            c.pending_model = (c.choice != want).then_some(want);
        } else {
            c.switch_model(want);
        }
        self.push(&mut c, Vec::new());
        Ok(())
    }

    /// Interrupts the turn; a process that does not react is killed.
    pub fn stop(&self, id: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        if !c.at_work() {
            return Ok(());
        }
        c.stopping = true;
        if let Some(p) = &c.process {
            let _ = p.send(&process::interrupt(&uuid::Uuid::new_v4().to_string()));
        }
        let (turn, timeout) = (c.turns, self.stop_timeout);
        let weak = Arc::downgrade(&chat);
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            if let Some(chat) = weak.upgrade() {
                let c = lock(&chat);
                if c.at_work()
                    && c.turns == turn
                    && let Some(p) = &c.process
                {
                    // `on_exit` does the rest.
                    p.end();
                }
            }
        });
        Ok(())
    }

    /// After a failure: starts over with a new process. The last message is
    /// sent again only if Claude Code never recorded it.
    pub fn retry(self: &Arc<Self>, id: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        c.check_alive()?;
        if c.at_work() {
            return Err(ChatError::new("busy", "Claude is still working"));
        }
        let (closed, ending) = c.drop_process();
        if ending.is_some() {
            wait(ending);
            self.settle(&mut c);
        }
        if self.is_recorded(&c) {
            c.error = None;
            c.phase = Phase::Idle;
            self.push(&mut c, closed);
        } else {
            self.start_turn(&chat, &mut c, closed);
        }
        Ok(())
    }

    /// Ends the chat's process, for the chat to go on in another place;
    /// returns its folder.
    pub fn release(&self, id: &str) -> Result<PathBuf, ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        if self.host.transcript(&c.id, &c.cwd).is_none() {
            return Err(ChatError::new("empty", "Send a message first"));
        }
        let (closed, ending) = c.drop_process();
        // Whatever happened here, the transcript is the truth from now on.
        c.error = None;
        c.last = None;
        c.read = None;
        c.end_turn(Phase::Idle);
        wait(ending);
        self.settle(&mut c);
        self.push(&mut c, closed);
        Ok(c.cwd.clone())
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
        let (_, ending) = c.drop_process();
        // Gone from the map only once nothing of it runs: `shutdown` waits
        // for what the map holds.
        wait(ending);
        drop(c);
        lock(&self.chats).remove(id);
        Ok(())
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

    pub fn live_tasks(&self) -> Vec<LiveTask> {
        let mut tasks: BTreeMap<String, LiveTask> = BTreeMap::new();
        for chat in self.all() {
            let c = lock(&chat);
            let (true, Some(issue)) = (c.at_work(), &c.issue) else {
                continue;
            };
            let state = c.state();
            tasks
                .entry(issue.key.clone())
                .and_modify(|t| t.state = t.state.max(state))
                .or_insert_with(|| LiveTask {
                    issue: issue.clone(),
                    state,
                });
        }
        tasks.into_values().collect()
    }

    /// Interrupts what is running, waits up to `grace`, ends every process.
    pub fn shutdown(&self, grace: Duration) {
        for chat in self.all() {
            let mut c = lock(&chat);
            c.stopping = true;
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
                let ending = c.drop_process().1?;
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
    use crate::chat::process::tests::fake_claude;
    use std::sync::mpsc;

    struct Fake {
        dir: PathBuf,
        bin: PathBuf,
        updates: Mutex<mpsc::Sender<ChatUpdate>>,
        known: Mutex<HashMap<String, Known>>,
        modes: Mutex<HashMap<String, SavedMode>>,
        models: Mutex<HashMap<String, SavedModel>>,
        limits: Mutex<Vec<Limits>>,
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
        fn launch(&self, _i: &Issue, _cwd: &Path) -> Result<Launch, ChatError> {
            if !self.bin.is_file() {
                return Err(ChatError::new("not_found", "claude not found"));
            }
            Ok(Launch {
                bin: self.bin.clone(),
                env: BTreeMap::from([("OUT".into(), self.dir.to_string_lossy().into())]),
                context: ChatContext::default(),
            })
        }
        fn saved_mode(&self, id: &str) -> Option<SavedMode> {
            lock(&self.modes).get(id).cloned()
        }
        fn save_mode(&self, id: &str, mode: &SavedMode) {
            lock(&self.modes).insert(id.into(), mode.clone());
        }
        fn saved_model(&self, id: &str) -> Option<SavedModel> {
            lock(&self.models).get(id).cloned()
        }
        fn save_model(&self, id: &str, model: &SavedModel) {
            lock(&self.models).insert(id.into(), model.clone());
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
    }

    struct Fx {
        m: Arc<Manager>,
        host: Arc<Fake>,
        rx: mpsc::Receiver<ChatUpdate>,
        _dir: tempfile::TempDir,
    }

    /// Helpers for the fake: `rec` records the message like Claude Code does,
    /// `ok`/`ask` print the usual events. `read` skips what jirmux asks about the
    /// model and the context; `command read` does not.
    const LIB: &str = r#"
echo "$@" >> "$OUT/args"; echo x >> "$OUT/starts"
all="$*"; id=${all##* }
read() { while command read "$@"; do case "$l" in *get_settings*|*get_context_usage*) l=;; *) return 0;; esac; done; return 1; }
rec() { printf '%s\n' "$1" >> "$OUT/$id.jsonl"; }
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
            limits: Mutex::default(),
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
        fn snap(&self, id: &str) -> ChatSnapshot {
            self.m.snapshot(id, 200).unwrap()
        }
        /// Waits until the file has `n` lines.
        fn lines_of(&self, name: &str, n: usize) {
            let end = Instant::now() + Duration::from_secs(10);
            while self.file(name).lines().count() < n {
                assert!(Instant::now() < end, "{name} has fewer than {n} lines");
                std::thread::sleep(Duration::from_millis(20));
            }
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

    const LOOP_OK: &str = r#"while read -r l; do rec "$l"; case "$l" in *'"type":"user"'*) say m$((n=n+1)) hi; ok;; esac; done"#;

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
        assert_eq!(f.send(&id, "one").unwrap_err().code, "busy");
        assert_eq!(f.send(&id, "  ").unwrap_err().code, "busy");
        let end = Instant::now() + Duration::from_secs(10);
        while f.file("starts").is_empty() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(f.m.pids().len(), 1);
        assert_eq!(f.file("starts").lines().count(), 1);
        assert_eq!(f.snap(&id).items.len(), 1);
        assert_eq!(f.m.busy(), 1);
    }

    const ASK_BASH: &str = r#"read -r l; rec "$l"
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
        assert_eq!(f.send(&id, "more").unwrap_err().code, "busy");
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
        std::fs::write(f.host.dir.join("go"), "").unwrap();
        let meta = f.meta_when(&id, |m| m.model == pick("m-b", "low"));
        assert!(!meta.model_pending);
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
    fn an_old_answer_does_not_undo_a_choice() {
        let mut c = Chat::new("c", "K-1", "/w".into(), Path::new("/w"));
        let applied =
            json!({"subtype":"success","response":{"applied":{"model":"old","effort":"low"}}});
        c.live = Some(pick("old", "low"));
        c.choice = pick("new", "low");
        c.choices = 2;
        c.on_model_answer("settings:any:1", &applied);
        assert_eq!(c.live, Some(pick("old", "low")));
        c.live = Some(pick("new", "low"));
        c.switching = Some(Switching {
            request_id: "model:1".into(),
            choice: None,
            live: None,
        });
        c.on_model_answer("settings:any:2", &applied);
        c.on_model_answer("model:0", &json!({"subtype":"error","error":"no"}));
        assert_eq!(c.model(), pick("new", "low"));
        assert_eq!(c.choice, pick("new", "low"));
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
                window: Some(200),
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
    fn retry_repeats_only_an_unrecorded_message() {
        // Dies before recording, then works.
        let f = fx(r#"read -r l; [ $(wc -l < "$OUT/starts") = 1 ] && exit 1
echo "$l" >> "$OUT/in"; rec "$l"; ok; read -r l"#);
        let id = f.chat();
        f.send(&id, "do it").unwrap();
        f.until(ChatState::Failed);
        f.m.retry(&id).unwrap();
        f.until(ChatState::Finished);
        assert_eq!(f.file("in").matches("do it").count(), 1);
        assert_eq!(f.snap(&id).items.len(), 1);

        // Dies after recording.
        let f = fx(r#"read -r l; rec "$l"; exit 1"#);
        let id = f.chat();
        f.send(&id, "do it").unwrap();
        f.until(ChatState::Failed);
        f.m.retry(&id).unwrap();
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
    fn missing_claude_fails_the_chat_and_keeps_the_message() {
        let f = fx(LOOP_OK);
        std::fs::remove_file(&f.host.bin).unwrap();
        let id = f.chat();
        f.send(&id, "x").unwrap();
        let u = f.until(ChatState::Failed);
        assert_eq!(u.meta.error.unwrap().code, "not_found");
        assert_eq!(f.snap(&id).items.len(), 1);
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
        let live = f.m.live_tasks();
        assert_eq!(live.len(), 1);
        assert_eq!(
            (live[0].issue.key.as_str(), live[0].state),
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
        assert_eq!(f.m.retry(&id).unwrap_err().code, "gone");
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

    #[test]
    fn release_stops_the_process() {
        let f = fx(LOOP_OK);
        let id = f.chat();
        assert_eq!(f.m.release(&id).unwrap_err().code, "empty");
        f.send(&id, "x").unwrap();
        f.until(ChatState::Finished);
        assert!(f.m.is_running(&id));
        let cwd = f.m.release(&id).unwrap();
        assert_eq!(cwd, f.host.dir.join("wt/K-1"));
        assert_eq!(f.snap(&id).meta.state, ChatState::NotRunning);
        assert!(f.m.pids().is_empty() && !f.m.is_running(&id));
    }

    /// Whether the process ends within a while.
    fn gone(pid: i32) -> bool {
        (0..150).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            // SAFETY: signal 0 only asks whether the process exists.
            unsafe { libc::kill(pid, 0) != 0 }
        })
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
        f.m.release(&id).unwrap();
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
    fn a_dead_chat_follows_what_was_done_in_rex() {
        let f = fx(r#"read -r l; rec "$l"; exit 1"#);
        let id = f.chat();
        f.send(&id, "do it").unwrap();
        f.until(ChatState::Failed);
        f.m.release(&id).unwrap();
        let meta = f.snap(&id).meta;
        assert_eq!((meta.state, meta.error), (ChatState::NotRunning, None));
        append(
            &f,
            &id,
            r#"{"type":"user","uuid":"z","message":{"content":"in rex"}}"#,
        );
        assert_eq!(f.snap(&id).items.len(), 2);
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
        assert_eq!(f.snap(&id).items.len(), 1);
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
        assert_eq!((f.m.busy(), f.m.live_tasks().len()), (1, 1));
        assert_eq!(f.send(&id, "more").unwrap_err().code, "busy");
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
        f.m.release(&id).unwrap();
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
        Arc::new(Manager::new(f.host.clone()))
    }

    const MODE_AUTO: &str = r#"{"type":"user","permissionMode":"auto","message":{"content":"x"}}"#;

    #[test]
    fn try_again_keeps_the_mode_chosen_during_the_turn() {
        let f = fx(&format!(
            r#"read -r l; sleep 0.3; rec "$l"; rec '{MODE_AUTO}'; echo '{{"type":"result","subtype":"success","is_error":true,"result":"boom"}}'; read -r l"#
        ));
        let id = f.chat();
        f.send(&id, "x").unwrap();
        f.m.set_mode(&id, "manual").unwrap();
        assert_eq!(f.until(ChatState::Failed).meta.mode, "manual");
        f.m.retry(&id).unwrap();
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
    fn a_new_message_waits_for_the_lost_one() {
        let f = fx("read -r l; exit 1");
        let id = f.chat();
        f.send(&id, "do it").unwrap();
        f.until(ChatState::Failed);
        assert_eq!(f.send(&id, "go on").unwrap_err().code, "unsent");
        assert_eq!(f.snap(&id).items.len(), 1);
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
        // The way out is Try again.
        let e = f.until(ChatState::Failed).meta.error.unwrap();
        assert_eq!(e.code, "unsent");
        append(&f, &id, &mode_line("auto"));
        assert_eq!(f.snap(&id).items.len(), 1);
        assert_eq!(f.send(&id, "more").unwrap_err().code, "unsent");
        f.m.retry(&id).unwrap();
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
    fn open_in_rex_after_a_lost_message_follows_rex() {
        let f = fx("read -r l; exit 1");
        let id = f.chat();
        append(&f, &id, &mode_line("auto"));
        f.send(&id, "lost").unwrap();
        f.until(ChatState::Failed);
        f.m.release(&id).unwrap();
        append(
            &f,
            &id,
            r#"{"type":"user","uuid":"z","permissionMode":"default","message":{"content":"in rex"}}"#,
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
}
