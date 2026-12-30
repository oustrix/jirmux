//! What a run is made of, what can happen to it, and what it asks to be done.

use super::*;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PipeState {
    #[default]
    Waiting,
    Working,
    NeedsYou,
    Interrupted,
    /// A check has ended and found something, which is dealt with once the other
    /// check has ended too.
    Found,
    Done,
}

/// Why a step is `NeedsYou` or `Interrupted`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum Why {
    Approval,
    Question,
    NoBlock,
    Failed {
        message: String,
    },
    Stopped,
    ChatDeleted,
    Repos {
        repos: Vec<WantedRepo>,
    },
    /// The tests were checked, and not all is well: see the step's result.
    Tests,
    /// The same of a review: see `Run.book`.
    Findings,
    /// The same of a command, where it has failed.
    Command,
    /// The code contradicts the solution, by the check of the plan for the stand.
    Stand,
    NoRevmux,
    /// The reviews have used what the settings allow.
    NoTokens,
    /// The loop has called the user; on the steps that have found something.
    Loop {
        hold: LoopHold,
    },
    /// The code of a task that was handed over changes stored data. What comes
    /// next runs it, so the user looks first.
    StoredData {
        files: Vec<Touched>,
    },
    Restarted,
    Limit {
        #[ts(type = "number")]
        until: i64,
        /// Claude Code's name of the limit. Without one it is the account's.
        #[serde(default)]
        #[ts(skip)]
        of: Option<String>,
    },
}

impl Why {
    /// A usage limit that no step of any task gets round before `until`. One of
    /// a single model holds only the step that met it: the others may run on
    /// another, or meet it themselves.
    pub fn holds_everyone(&self, now: i64) -> bool {
        match self {
            Why::Limit { until, of } => {
                let of_a_model = of.as_deref().is_some_and(|of| MODEL_LIMITS.contains(&of));
                *until > now && !of_a_model
            }
            _ => false,
        }
    }
}

/// What a step's chat has to be told. The chat manager may lose a message (one
/// sent in a turn is given back when the turn is stopped or the process dies),
/// so it is owed until a turn that has read it ends well. Told twice does no
/// harm.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Owed {
    /// The first message, which the runner sends.
    Task,
    /// It stood, or had begun with what else is owed.
    GoOn,
    Analysis,
    /// `Run.approved`, in place of the one it worked from.
    Solution,
    SentBack(String),
    ReposAdded(Vec<String>),
    ReposRefused(String),
    BadBlock(String),
    /// Those it asked for, which another part has.
    ReposTaken(Vec<String>),
    Uncommitted(Vec<String>),
    /// `Run::test_plan`, new or changed.
    TestPlan,
    /// What was checked has changed.
    Recheck,
    /// What the check of the tests has found.
    Findings(String),
    /// The solution was made before one listed its decisions.
    ListDecisions,
}

impl Owed {
    /// Changes what the step has to bring; the others only ask for it.
    pub(super) fn is_news(&self) -> bool {
        !matches!(
            self,
            Owed::Task
                | Owed::GoOn
                | Owed::BadBlock(_)
                | Owed::ReposTaken(_)
                | Owed::Uncommitted(_)
        )
    }
}

/// A message on its way to a step's chat: the end of its turn settles it.
#[derive(Clone, Debug, PartialEq)]
pub struct Letter {
    pub id: String,
    pub turn: u64,
    /// What of `StepRun::owed` it says.
    pub what: Vec<Owed>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct StepRun {
    pub state: PipeState,
    pub why: Option<Why>,
    pub chat: Option<String>,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
    /// Seconds in turns; the time between them does not count.
    #[ts(type = "number")]
    pub worked: i64,
    #[ts(type = "number")]
    pub tokens: u64,
    pub result: Option<StepResult>,

    // Only for the engine. A `run.json` of an earlier version may lack any.
    /// Since when its state and `why` are what they are.
    #[serde(default)]
    #[ts(skip)]
    pub since: Option<i64>,
    /// When the last turn that ended had begun.
    #[serde(default)]
    #[ts(skip)]
    pub last_turn: i64,
    #[serde(default)]
    #[ts(skip)]
    pub bad_blocks: u8,
    /// How often uncommitted changes were sent back.
    #[serde(default)]
    #[ts(skip)]
    pub dirty: u8,
    #[serde(default)]
    #[ts(skip)]
    pub retried: bool,
    /// The last question whether everything is committed; of the approval, the
    /// last `Action::Accept`.
    #[serde(default)]
    #[ts(skip)]
    pub check: u32,
    /// The user wrote after the step was done: its turns need no block.
    #[serde(default)]
    #[ts(skip)]
    pub reopened: bool,
    /// The commits the agent of a check was told to work on, once they are read. `Run.commits`
    /// may go on without it: a review looks at them too.
    #[serde(default)]
    #[ts(skip)]
    pub works_on: Option<Commits>,
    #[serde(default)]
    #[ts(skip)]
    pub owed: Vec<Owed>,
    /// What the user answered in this step, for a chat that replaces this one.
    #[serde(default)]
    #[ts(skip)]
    pub said: Vec<Owed>,
    /// The commands run since the check was asked for.
    #[serde(default)]
    #[ts(skip)]
    pub ran: Vec<Ran>,
    /// The commits that `result`, a check, holds for; empty until it is known.
    #[serde(default)]
    #[ts(skip)]
    pub checked: Commits,
    /// The commits its chat has last compared with the plan for the stand.
    #[serde(default)]
    #[ts(skip)]
    pub compared: Commits,
    /// The user has taken what the check found as it is.
    #[serde(default)]
    pub accepted: bool,
    /// The user lets the code go on without this review, command, or step of the plan
    /// for the stand.
    #[serde(default)]
    pub skipped: bool,
    /// Its review was begun anew by itself after a restart of jirmux.
    #[serde(default)]
    #[ts(skip)]
    pub restarted: bool,
    #[serde(skip)]
    #[ts(skip)]
    pub live: Live,
}

/// The commit each repository of the run is at.
pub type Commits = BTreeMap<String, String>;

/// What goes on in the chat of a step: nothing of it outlives jirmux, so it is
/// not saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// Since when a turn runs: not in `StepRun::worked` yet.
    pub turn_since: Option<i64>,
    pub silent: bool,
    /// The last turn ended while commands or agents of the chat went on. The
    /// step waits for them when it is `Working`, and a stop has to reach them in
    /// any state.
    pub background: bool,
    /// The turn jirmux has stopped: its end says nothing, and until it has come
    /// a message would be given back unread.
    pub stopping: Option<u64>,
    /// The last turn whose end has come: the chat manager counts anew for a new
    /// chat and after a restart.
    pub ended: u64,
    /// Whether the answer to the last `StepRun::check` is still awaited; of the
    /// approval, that to `Action::Accept`.
    pub checking: bool,
    /// Sent, and not settled by the end of a turn yet.
    pub letters: Vec<Letter>,
    /// A letter was lost, and what it said was not told again yet.
    pub lost: bool,
    /// What a review does now: the repository, and the stage revmux names. A command
    /// has no stages.
    pub stage: Option<(String, Option<String>)>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WaitsFor {
    /// The steps before it.
    Before,
    /// The test plan: it has finished but for that.
    TestPlan,
    /// Nothing: the task is done in Jira.
    TaskDone,
    /// The user's Continue.
    Continue,
    /// A place among the agents at work, or the end of a usage limit.
    Turn,
    /// jirmux, which looks whether it may accept the solution by itself.
    Rule,
}

/// A worktree the pipeline works in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Place {
    pub repo: String,
    pub path: PathBuf,
    /// The commit it started from.
    pub start: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct Run {
    pub issue: Issue,
    /// As it was when the run started, but for the parts of the task.
    pub scheme: Scheme,
    /// The scheme before the parts of the approved solution took the place of the
    /// step that writes code; `None`: it is as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(skip)]
    pub undivided: Option<Scheme>,
    /// The repositories a part had been given and a new solution made parts of their
    /// own, with the name of the one that had them: it may be at work there still.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(skip)]
    pub moved: BTreeMap<String, String>,
    /// As they were when the run started.
    pub agents: Vec<Agent>,
    #[ts(type = "number")]
    pub analysis_at: i64,
    #[ts(type = "number")]
    pub started_at: i64,
    pub paused: bool,
    pub steps: BTreeMap<String, StepRun>,
    /// Grows with every new solution or research, also when the run is made anew.
    pub solution_version: u32,
    pub approved: Option<Solution>,
    /// A later solution, which changes nothing until it is approved.
    pub offered: Option<Solution>,
    /// When the turn that offered it began.
    #[serde(default)]
    #[ts(skip)]
    pub offered_at: i64,
    pub places: Vec<Place>,
    /// As last seen: when a check with an agent began, or code was done.
    #[serde(default)]
    #[ts(skip)]
    pub commits: Commits,
    /// The task was analysed again after the approval, and no solution made
    /// since was approved, or research accepted.
    pub task_changed: bool,
    /// What the reviews and the check of the plan for the stand have found.
    #[serde(default)]
    pub book: Book,
    /// How far the loop has got; only in a task that was handed over.
    #[serde(default)]
    pub fixing: Fixing,
    /// The user has looked at it since it became ready.
    pub seen: bool,
    /// What changes stored data, and the user has let go on.
    #[serde(default)]
    #[ts(skip)]
    pub seen_data: Vec<Touched>,
    /// The commits that were looked at for that last.
    #[serde(default)]
    #[ts(skip)]
    pub scanned: Commits,

    /// Set by To factory and by the user's first approval. `None` in an approved
    /// run: it is of an older jirmux, and what is found is the user's.
    #[serde(default)]
    pub factory: Option<HandOver>,
    /// The user has talked about the last solution since it was made, or sent it
    /// back, and no other has come: it is not for the rule. A turn the Architect
    /// has begun by itself counts too: it cannot be told from the user's.
    #[serde(default)]
    #[ts(skip)]
    pub discussed: bool,
    /// Those taken with `approved`.
    #[serde(default)]
    pub choices: Vec<Choice>,
    /// It is paused because the task left the board, and not by the user.
    #[serde(default)]
    pub left_board: bool,
    /// The user has taken it out of the Inbox since it became ready. `None`: it
    /// was ready before there was an Inbox.
    #[serde(default)]
    pub filed: Option<bool>,
}

#[derive(Clone, Debug)]
pub enum Event {
    Began {
        step: String,
        chat: String,
    },
    StartFailed {
        step: String,
        message: String,
    },
    /// The chat has taken what `Action::Send`, or the runner, has sent it.
    Sent {
        chat: String,
        taken: Taken,
        what: Vec<Owed>,
    },
    /// The answer to `Action::StopChat`: the last turn of the chat. Its end may
    /// have been applied already, or be on its way.
    Stopping {
        chat: String,
        turn: u64,
    },
    TurnStarted {
        chat: String,
        turn: u64,
    },
    TurnEnded(TurnEnd),
    /// The runner begins the review of the step.
    /// `tokens`: so many the reviews of a task may use in the loop.
    ReviewBegan {
        step: String,
        tokens: u64,
    },
    /// Of the review or the command `check`: where it is, and what revmux does now, as it
    /// names it.
    OwnStage {
        step: String,
        check: u32,
        repo: String,
        /// None of a command.
        stage: Option<String>,
    },
    /// The answer to `Action::Review`, with its `check`.
    ReviewEnded {
        step: String,
        check: u32,
        outcome: Result<Reviewed, Failure>,
    },
    /// The runner begins the command of the step.
    CommandBegan {
        step: String,
    },
    /// The answer to `Action::Command`, with its `check`.
    CommandEnded {
        step: String,
        check: u32,
        outcome: Result<Commanded, Broken>,
    },
    /// The user does without the review, the command, or a step of the plan for the
    /// stand.
    SkipCheck {
        step: String,
    },
    /// The findings go back by themselves again, or a review is made though the
    /// tokens are used up: then `tokens` more may be.
    LoopOn {
        tokens: u64,
    },
    /// The branches of a run that is ready may have moved: they are looked at, and
    /// new commits checked.
    CheckAgain,
    /// What the user says to the disputed findings: those in `fix` have to be done,
    /// with the reasons of the others they agree.
    Disputes {
        fix: Vec<u32>,
    },
    /// The user has deleted the chat.
    ChatGone {
        chat: String,
    },
    /// jirmux sent it a message, and there is no such chat.
    ChatMissing {
        chat: String,
    },
    /// The chat has refused the message. One that was lost on the way is taken, and
    /// the end of its turn tells.
    NotTaken {
        chat: String,
        error: ChatError,
    },
    /// The answers to `Action::CheckClean`, with its `check`.
    Dirty {
        step: String,
        check: u32,
        repos: Vec<String>,
    },
    Clean {
        step: String,
        check: u32,
        commits: Commits,
        /// Only where `Run::looks_for_data`.
        touched: Vec<Touched>,
    },
    /// The user lets the code go on that changes stored data.
    StoredDataSeen {
        step: String,
    },
    /// The answer to `Action::ReadCommits`, if they can be read.
    /// With what they change, as in `Clean`, or why that cannot be told.
    Commits(Commits, Result<Vec<Touched>, String>),
    /// Whether everything is committed could not be found out.
    CheckFailed {
        step: String,
        check: u32,
        message: String,
    },
    Approved {
        version: u32,
        places: Vec<Place>,
        picks: Vec<Pick>,
    },
    /// The user hands the task over, or lets one that was go on.
    HandOver,
    /// The user takes the research as it is.
    ResearchAccepted {
        version: u32,
    },
    /// The answers to `Action::Accept`, with its `version` and `check`.
    Accepted {
        version: u32,
        check: u32,
        places: Vec<Place>,
    },
    NotAccepted {
        version: u32,
        check: u32,
        hold: Hold,
    },
    /// Another option of a decision that was taken; both by number.
    ChangeDecision {
        version: u32,
        decision: u32,
        option: u32,
    },
    SentBack {
        comment: String,
    },
    ReposAdded {
        step: String,
        places: Vec<Place>,
    },
    ReposRefused {
        step: String,
        comment: String,
    },
    OfferDropped,
    /// What the checks have found goes to the one who writes the code: that of both,
    /// whichever step is named.
    SendFindings {
        step: String,
    },
    /// It is taken as it is.
    AcceptFindings {
        step: String,
    },
    Pause,
    /// The task is not on the board any more.
    LeftBoard,
    /// The user takes the ready pipeline out of the Inbox.
    File,
    Continue,
    Stop,
    Retry {
        step: String,
    },
    Tick,
    Restarted,
    AnalysisRedone {
        at: i64,
    },
    Silent {
        step: String,
    },
    /// The chat that was silent is not any more.
    Heard {
        step: String,
    },
}

/// A review that has ended well.
#[derive(Clone, Debug)]
pub struct Reviewed {
    /// One for each repository.
    pub reports: Vec<Report>,
    /// Where all of them were from its beginning to its end.
    pub commits: Commits,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `what`: what of `StepRun::owed` the text says.
    Send {
        chat: String,
        text: String,
        what: Vec<Owed>,
    },
    StopChat {
        chat: String,
    },
    CheckClean {
        step: String,
        check: u32,
    },
    ReadCommits,
    /// Have the commits reviewed.
    Review {
        step: String,
        check: u32,
    },
    /// Run its command where there are new commits.
    Command {
        step: String,
        check: u32,
    },
    /// The review or the command of the step, if it is going on.
    StopOwn {
        step: String,
    },
    /// Make the worktrees of the solution, if the rule for them holds.
    Accept {
        version: u32,
        check: u32,
    },
    Notify {
        news: News,
        step: String,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum News {
    Approval,
    NeedsYou,
    Ready,
    Silent,
}

impl Live {
    /// The end of a turn is still to come.
    pub(super) fn turn_to_come(&self) -> bool {
        self.turn_since.is_some() || !self.letters.is_empty()
    }

    pub(super) fn goes_on(&self) -> bool {
        self.turn_to_come() || self.background
    }
}

impl StepRun {
    pub(super) fn set(&mut self, state: PipeState, why: Option<Why>) {
        self.state = state;
        self.why = why;
        self.live.checking = false;
        if state != PipeState::Done {
            self.finished_at = None;
        }
    }

    pub(super) fn finish(&mut self, now: i64) {
        self.set(PipeState::Done, None);
        self.finished_at = Some(now);
        self.reopened = false;
        self.owed.clear();
        self.start_counting_again();
    }

    pub(super) fn owe(&mut self, what: Owed) {
        // A letter on its way may say an older one, as of the solution.
        for letter in &mut self.live.letters {
            letter.what.retain(|w| *w != what);
        }
        if !self.owed.contains(&what) {
            self.owed.push(what);
        }
    }

    pub(super) fn owes_task(&self) -> bool {
        self.owed.contains(&Owed::Task)
    }

    pub(super) fn is_told(&self, what: &Owed) -> bool {
        self.live.letters.iter().any(|l| l.what.contains(what))
    }

    /// What is owed and not on its way.
    pub(super) fn untold(&self) -> Vec<Owed> {
        let owed = self.owed.iter().filter(|o| !self.is_told(o));
        owed.cloned().collect()
    }

    /// Of the turn that ends, or of one before it, and not going on to the next.
    pub(super) fn settle_letters(&mut self, end: &TurnEnd) -> Vec<Letter> {
        for letter in self.live.letters.iter_mut().filter(|l| l.turn <= end.turn) {
            if end.waiting.contains(&letter.id) {
                letter.turn = end.turn + 1;
            }
        }
        self.live
            .letters
            .extract_if(.., |l| l.turn <= end.turn)
            .collect()
    }

    /// No turn that has read the letters ended well: what they say is told
    /// again. One that `worked` has at least read its task, which came first. A
    /// step that is done is told nothing again.
    pub(super) fn told_in_vain(&mut self, letters: &[Letter], worked: bool) {
        if letters.is_empty() || self.state == PipeState::Done {
            return;
        }
        if worked {
            self.owed.retain(|o| *o != Owed::Task);
        }
        self.owe(Owed::GoOn);
    }

    pub(super) fn start_counting_again(&mut self) {
        self.bad_blocks = 0;
        self.dirty = 0;
        self.retried = false;
        self.restarted = false;
    }

    pub(super) fn close_turn(&mut self, now: i64) {
        if let Some(since) = self.live.turn_since.take() {
            self.worked += (now - since).max(0);
            self.last_turn = since;
        }
        self.live.silent = false;
    }

    /// Stops the chat, or what jirmux runs itself in the step `id`, which has none; the
    /// step's state, and the turn without a chat, are the caller's.
    pub(super) fn stop(&mut self, id: &str, actions: &mut Vec<Action>) {
        actions.push(match &self.chat {
            Some(chat) => Action::StopChat { chat: chat.clone() },
            None => Action::StopOwn { step: id.into() },
        });
    }

    pub(super) fn message(&mut self, text: String, what: Vec<Owed>, actions: &mut Vec<Action>) {
        if let Some(chat) = &self.chat {
            actions.push(Action::Send {
                chat: chat.clone(),
                text,
                what,
            });
        }
    }

    /// `step`: its own id.
    pub(super) fn need(&mut self, step: &str, why: Why, actions: &mut Vec<Action>) {
        self.set(PipeState::NeedsYou, Some(why));
        actions.push(notify(News::NeedsYou, step));
    }

    /// At work, and not heard of for long.
    pub fn is_silent(&self) -> bool {
        self.live.silent && self.state == PipeState::Working
    }

    /// Continue sets it to work. A question is answered in the chat, unless its
    /// agent was not told all.
    pub(super) fn stands(&self) -> bool {
        self.state == PipeState::Interrupted
            || self.why == Some(Why::Question) && !self.owed.is_empty()
    }

    /// Also beside the task: its first turn may have read that already.
    fn owe_recheck(&mut self) {
        if self.chat.is_some() {
            self.owe(Owed::Recheck);
        }
    }

    /// What was found, and what ran, was of other code or another plan.
    pub(super) fn forget_check(&mut self) {
        // It owes a result again, whoever wrote to it.
        self.reopened = false;
        self.result = None;
        self.checked.clear();
        self.ran.clear();
        self.accepted = false;
        self.skipped = false;
    }

    /// A check waits until the steps before it are done again.
    pub(super) fn put_off(&mut self, id: &str, actions: &mut Vec<Action>) {
        if self.why == Some(Why::ChatDeleted) {
            return;
        }
        if self.state == PipeState::Working {
            self.stop(id, actions);
        }
        if self.chat.is_none() {
            // Without an agent: how often it has failed says nothing about other code.
            self.start_counting_again();
        }
        self.set(PipeState::Waiting, None);
        self.owe_recheck();
    }

    /// Its result is about findings the user, or another check, is waited for.
    pub(super) fn has_found(&self) -> bool {
        self.state == PipeState::Found
            || matches!(
                self.why,
                Some(Why::Tests | Why::Findings | Why::Command | Why::Stand | Why::Loop { .. })
            )
    }

    /// `until` as Claude Code told it, if it did.
    pub(super) fn limited(&mut self, until: Option<i64>, of: Option<String>, now: i64) {
        // A time already past would be tried at once, again and again.
        let until = until.filter(|&at| at > now).unwrap_or(now + LIMIT_WAIT);
        self.set(PipeState::Interrupted, Some(Why::Limit { until, of }));
    }

    /// Nothing that was found holds any more.
    pub(super) fn check_anew(&mut self) {
        self.forget_check();
        self.owe_recheck();
    }

    /// What jirmux runs itself is at work; its number.
    pub(super) fn begin_own(&mut self, now: i64) -> u32 {
        self.forget_check();
        self.started_at.get_or_insert(now);
        self.set(PipeState::Working, None);
        self.live.turn_since = Some(now);
        self.live.stage = None;
        self.check += 1;
        self.live.checking = true;
        self.check
    }

    pub(super) fn awaits(&self, check: u32) -> bool {
        self.live.checking && self.check == check
    }
}
