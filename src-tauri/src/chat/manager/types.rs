//! What the UI and the pipeline are told of the chats, and what the manager needs of its host.

use super::*;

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
