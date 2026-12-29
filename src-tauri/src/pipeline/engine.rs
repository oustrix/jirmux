//! The pipeline of one task: what happened goes in, what to do comes out. Pure:
//! no clock, no files, no locks, so that every rule can be tested by itself.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::agents::{Access, Agent};
use super::evidence;
use super::factory::{self, Choice, HandOver, Hold, Pick};
use super::findings::{Book, Report};
use super::fixing::{Fixing, LoopHold};
use super::prompts;
use super::result::{Block, Research, Solution, StepResult, TestPlan, WantedRepo, read_block};
use super::revmux::Failure;
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme};
use super::stored::Touched;
use crate::chat::manager::{ChatError, Ran, Taken, TurnAnswer, TurnEnd};
use crate::jira::{Issue, TaskKind};

mod checks;

pub(super) const APPROVED: &str = "The solution is already approved";
const OTHER_KIND: &str = "The kind of the task has changed: start over to have the steps for it";

/// How often a bad result block, or uncommitted changes, are sent back.
const SEND_BACK: u8 = 2;
/// How long to wait for a limit that does not say when it resets.
const LIMIT_WAIT: i64 = 1800;
/// The limits that name a model, of `rateLimitType` in the SDK's
/// `SDKRateLimitInfo` (Claude Code 2.1.358). The others there: `five_hour`,
/// `seven_day`, `seven_day_overage_included` and `overage`.
const MODEL_LIMITS: [&str; 2] = ["seven_day_opus", "seven_day_sonnet"];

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
    fn is_news(&self) -> bool {
        !matches!(
            self,
            Owed::Task | Owed::GoOn | Owed::BadBlock(_) | Owed::Uncommitted(_)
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
    /// The commits Unit QA was told to work on, once they are read. `Run.commits`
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
    /// The user has taken what the check found as it is.
    #[serde(default)]
    pub accepted: bool,
    /// The user lets the code go on without this review.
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
    /// What a review does now: the repository, and the stage revmux names.
    pub stage: Option<(String, String)>,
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
    /// As they were when the run started.
    pub scheme: Scheme,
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
    /// As last seen: when a step that runs commands began, or code was done.
    #[serde(default)]
    #[ts(skip)]
    pub commits: Commits,
    /// The task was analysed again after the approval, and no solution made
    /// since was approved, or research accepted.
    pub task_changed: bool,
    /// What the reviews have found.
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
    /// Of the review `check`: what revmux does now, as it names it.
    ReviewStage {
        step: String,
        check: u32,
        repo: String,
        stage: String,
    },
    /// The answer to `Action::Review`, with its `check`.
    ReviewEnded {
        step: String,
        check: u32,
        outcome: Result<Reviewed, Failure>,
    },
    /// The user does without the review.
    SkipReview {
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
    /// The review of the run, if one is going on.
    StopReview,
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
    fn turn_to_come(&self) -> bool {
        self.turn_since.is_some() || !self.letters.is_empty()
    }

    fn goes_on(&self) -> bool {
        self.turn_to_come() || self.background
    }
}

impl StepRun {
    fn set(&mut self, state: PipeState, why: Option<Why>) {
        self.state = state;
        self.why = why;
        self.live.checking = false;
        if state != PipeState::Done {
            self.finished_at = None;
        }
    }

    fn finish(&mut self, now: i64) {
        self.set(PipeState::Done, None);
        self.finished_at = Some(now);
        self.reopened = false;
        self.owed.clear();
        self.start_counting_again();
    }

    fn owe(&mut self, what: Owed) {
        // A letter on its way may say an older one, as of the solution.
        for letter in &mut self.live.letters {
            letter.what.retain(|w| *w != what);
        }
        if !self.owed.contains(&what) {
            self.owed.push(what);
        }
    }

    fn owes_task(&self) -> bool {
        self.owed.contains(&Owed::Task)
    }

    fn is_told(&self, what: &Owed) -> bool {
        self.live.letters.iter().any(|l| l.what.contains(what))
    }

    /// What is owed and not on its way.
    fn untold(&self) -> Vec<Owed> {
        let owed = self.owed.iter().filter(|o| !self.is_told(o));
        owed.cloned().collect()
    }

    /// Of the turn that ends, or of one before it, and not going on to the next.
    fn settle_letters(&mut self, end: &TurnEnd) -> Vec<Letter> {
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
    fn told_in_vain(&mut self, letters: &[Letter], worked: bool) {
        if letters.is_empty() || self.state == PipeState::Done {
            return;
        }
        if worked {
            self.owed.retain(|o| *o != Owed::Task);
        }
        self.owe(Owed::GoOn);
    }

    fn start_counting_again(&mut self) {
        self.bad_blocks = 0;
        self.dirty = 0;
        self.retried = false;
        self.restarted = false;
    }

    fn close_turn(&mut self, now: i64) {
        if let Some(since) = self.live.turn_since.take() {
            self.worked += (now - since).max(0);
            self.last_turn = since;
        }
        self.live.silent = false;
    }

    /// Stops the chat, or the review, which has none; the step's state, and the
    /// turn of a review, are the caller's.
    fn stop(&mut self, actions: &mut Vec<Action>) {
        actions.push(match &self.chat {
            Some(chat) => Action::StopChat { chat: chat.clone() },
            None => Action::StopReview,
        });
    }

    fn message(&mut self, text: String, what: Vec<Owed>, actions: &mut Vec<Action>) {
        if let Some(chat) = &self.chat {
            actions.push(Action::Send {
                chat: chat.clone(),
                text,
                what,
            });
        }
    }

    /// `step`: its own id.
    fn need(&mut self, step: &str, why: Why, actions: &mut Vec<Action>) {
        self.set(PipeState::NeedsYou, Some(why));
        actions.push(notify(News::NeedsYou, step));
    }

    /// At work, and not heard of for long.
    pub fn is_silent(&self) -> bool {
        self.live.silent && self.state == PipeState::Working
    }

    /// Continue sets it to work. A question is answered in the chat, unless its
    /// agent was not told all.
    fn stands(&self) -> bool {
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
    fn forget_check(&mut self) {
        // It owes a result again, whoever wrote to it.
        self.reopened = false;
        self.result = None;
        self.checked.clear();
        self.ran.clear();
        self.accepted = false;
        self.skipped = false;
    }

    /// A check waits until the steps before it are done again.
    fn put_off(&mut self, actions: &mut Vec<Action>) {
        if self.why == Some(Why::ChatDeleted) {
            return;
        }
        if self.state == PipeState::Working {
            self.stop(actions);
        }
        if self.chat.is_none() {
            // A review: how often it has failed says nothing about other code.
            self.start_counting_again();
        }
        self.set(PipeState::Waiting, None);
        self.owe_recheck();
    }

    /// Its result is about findings the user, or the other check, is waited for.
    fn has_found(&self) -> bool {
        self.state == PipeState::Found
            || matches!(
                self.why,
                Some(Why::Tests | Why::Findings | Why::Loop { .. })
            )
    }

    /// `until` as Claude Code told it, if it did.
    fn limited(&mut self, until: Option<i64>, of: Option<String>, now: i64) {
        // A time already past would be tried at once, again and again.
        let until = until.filter(|&at| at > now).unwrap_or(now + LIMIT_WAIT);
        self.set(PipeState::Interrupted, Some(Why::Limit { until, of }));
    }

    /// Nothing that was found holds any more.
    fn check_anew(&mut self) {
        self.forget_check();
        self.owe_recheck();
    }

    fn awaits(&self, check: u32) -> bool {
        self.live.checking && self.check == check
    }
}

impl Run {
    pub fn new(
        issue: Issue,
        scheme: Scheme,
        agents: Vec<Agent>,
        analysis_at: i64,
        now: i64,
    ) -> Run {
        let steps = scheme
            .steps
            .iter()
            .map(|step| {
                let mut run = StepRun::default();
                if step.kind == PipeKind::Analysis {
                    run.finish(analysis_at);
                }
                (step.id.clone(), run)
            })
            .collect();
        Run {
            issue,
            scheme,
            agents,
            analysis_at,
            started_at: now,
            paused: false,
            steps,
            solution_version: 0,
            approved: None,
            offered: None,
            offered_at: 0,
            places: Vec::new(),
            commits: Commits::new(),
            task_changed: false,
            book: Book::default(),
            fixing: Fixing::default(),
            seen: false,
            seen_data: Vec::new(),
            scanned: Commits::new(),
            factory: None,
            choices: Vec::new(),
            discussed: false,
            left_board: false,
            filed: Some(false),
        }
    }

    /// As a file has it.
    #[cfg(test)]
    pub fn at_rest(mut self) -> Run {
        for s in self.steps.values_mut() {
            s.live = Live::default();
        }
        self
    }

    /// An event that came too late, or is about a chat of nobody here, changes
    /// nothing. An error is for who asked, and changes nothing either.
    pub fn apply(&mut self, event: Event, now: i64) -> Result<Vec<Action>, String> {
        let mut next = self.clone();
        let mut actions = Vec::new();
        next.handle(event, now, &mut actions)?;
        next.settle(now, &mut actions);
        for (id, s) in &mut next.steps {
            let before = self.steps.get(id).map(|s| (s.state, &s.why));
            if before != Some((s.state, &s.why)) {
                s.since = Some(now);
            }
        }
        *self = next;
        Ok(actions)
    }

    /// Steps to start, of an agent or a review; none while paused.
    pub fn startable(&self) -> Vec<String> {
        self.scheme
            .steps
            .iter()
            .filter(|s| self.can_start(s))
            .map(|s| s.id.clone())
            .collect()
    }

    pub fn chat_step(&self, chat: &str) -> Option<&str> {
        self.steps
            .iter()
            .find(|(_, s)| s.chat.as_deref() == Some(chat))
            .map(|(id, _)| id.as_str())
    }

    pub fn is_ready(&self) -> bool {
        self.scheme
            .steps
            .iter()
            .any(|s| s.kind == PipeKind::Ready && self.is(&s.id, PipeState::Done))
    }

    /// The solution an approval of `version` is about: the first one, or a later
    /// one that is offered.
    pub fn to_approve(&self, version: u32) -> Result<&Solution, String> {
        if self.is_other_kind() {
            return Err(OTHER_KIND.into());
        }
        let solution = match self.open_approval() {
            Some(_) => self.proposed().ok_or("There is no solution to approve")?,
            None => {
                let offered = self.offered.as_ref();
                offered.ok_or("No solution waits for an approval")?
            }
        };
        if version != self.solution_version {
            return Err("The solution has changed: look at the new one".into());
        }
        Ok(solution)
    }

    fn is(&self, id: &str, state: PipeState) -> bool {
        self.steps.get(id).is_some_and(|s| s.state == state)
    }

    fn can_start(&self, step: &PipeStep) -> bool {
        !self.paused
            && matches!(step.kind, PipeKind::Agent { .. } | PipeKind::Revmux)
            && self.steps.get(&step.id).is_some_and(|s| {
                s.state == PipeState::Waiting
                    && s.live.stopping.is_none()
                    && (s.chat.is_none() || s.owes_task())
            })
            && self.led_to(&step.id)
    }

    /// Everything before the step is done: not only its `after`, as a step
    /// further back may have been opened again.
    fn led_to(&self, id: &str) -> bool {
        let mut before = self.scheme.ancestors(id).into_iter();
        let is_check = self.checks_tests(id) || self.is_review(id);
        before.all(|id| self.is(&id, PipeState::Done)) && !(is_check && self.asks_about_data())
    }

    /// The user looks at what changes stored data, or talks about it. It holds the
    /// checks wherever that step stands: they run the code of all.
    fn asks_about_data(&self) -> bool {
        let asks = |s: &StepRun| match s.state {
            PipeState::NeedsYou => s.reopened || matches!(s.why, Some(Why::StoredData { .. })),
            PipeState::Working | PipeState::Interrupted => s.reopened,
            _ => false,
        };
        let mut steps = self.steps.iter();
        steps.any(|(id, s)| asks(s) && self.looks_for_data(id))
    }

    /// Before that it holds no work: only the user looks at it when they want.
    pub fn counts_for_user(&self) -> bool {
        self.factory.is_some() || self.approved.is_some()
    }

    pub fn is_at_work(&self) -> bool {
        self.steps.values().any(|s| s.state == PipeState::Working)
    }

    /// Nothing is left to do.
    fn is_over(&self) -> bool {
        self.is_ready() && !self.is_at_work()
    }

    /// Whether a Pause would change anything.
    pub fn can_pause(&self) -> bool {
        !self.paused && !self.is_over()
    }

    /// Whether a Continue would; what a limit holds goes on by itself.
    pub fn can_continue(&self) -> bool {
        let limited = |s: &StepRun| matches!(s.why, Some(Why::Limit { .. }));
        let mut steps = self.steps.values();
        self.paused && !self.is_over() || steps.any(|s| s.stands() && !limited(s))
    }

    /// Nobody needs the solution of a task that is done.
    pub fn held_as_done(&self, id: &str) -> bool {
        self.issue.is_done() && !self.scheme.past_approval(id)
    }

    /// What a step that is `Waiting` waits for.
    pub fn waits_for(&self, id: &str) -> Option<WaitsFor> {
        self.is(id, PipeState::Waiting).then(|| {
            if !self.led_to(id) {
                WaitsFor::Before
            } else if self.awaits_plan(id) && self.steps[id].owed.is_empty() {
                WaitsFor::TestPlan
            } else if self.held_as_done(id) {
                WaitsFor::TaskDone
            } else if self.paused {
                WaitsFor::Continue
            } else if self.scheme.step(id).map(|s| &s.kind) == Some(&PipeKind::Approval) {
                WaitsFor::Rule
            } else {
                WaitsFor::Turn
            }
        })
    }

    fn edits(&self, id: &str) -> bool {
        self.scheme.access_of(id, &self.agents) == Some(Access::Edit)
    }

    /// Whether the user has to see first what of its code changes stored data.
    pub fn looks_for_data(&self, id: &str) -> bool {
        self.factory.is_some() && self.edits(id)
    }

    /// What it ends with holds only for the commits it began with.
    fn checks_tests(&self, id: &str) -> bool {
        self.result_kind(id) == Some(ResultKind::TestCheck)
    }

    fn uses_places(&self, id: &str) -> bool {
        let access = self.scheme.access_of(id, &self.agents);
        access.is_some_and(Access::uses_places)
    }

    fn result_kind(&self, id: &str) -> Option<ResultKind> {
        self.scheme.step(id)?.result_kind()
    }

    /// The scheme has at most one that brings a solution, a test plan or its check.
    fn step_with(&self, kind: ResultKind) -> Option<String> {
        let mut steps = self.scheme.steps.iter();
        let step = steps.find(|s| s.result_kind() == Some(kind))?;
        Some(step.id.clone())
    }

    pub fn test_plan(&self) -> Option<&TestPlan> {
        match &self.run_with(ResultKind::TestPlan)?.1.result {
            Some(StepResult::TestPlan(plan)) => Some(plan),
            _ => None,
        }
    }

    /// It has begun, and a plan it has to be told is still being made.
    fn awaits_plan(&self, id: &str) -> bool {
        let begun = self.steps.get(id).is_some_and(|s| s.chat.is_some());
        let receives = self.scheme.step(id).map_or(&[][..], PipeStep::receives);
        begun && receives.iter().any(|from| !self.is(from, PipeState::Done))
    }

    /// Why the result cannot be taken, though its form is right.
    fn fault(&self, id: &str, result: &StepResult) -> Option<String> {
        match result {
            StepResult::TestPlan(plan) => evidence::plan_fault(plan, self.approved.as_ref()?),
            StepResult::TestCheck(check) => {
                let agent = self.scheme.agent_of(id, &self.agents)?;
                let (plan, ran) = (self.test_plan()?, &self.steps.get(id)?.ran);
                evidence::check_fault(check, plan, ran, &self.places, &agent.commands)
            }
            StepResult::Research(research) => {
                let lost = research.lost(self.research()?);
                let lost: Vec<_> = lost.iter().map(u32::to_string).collect();
                (!lost.is_empty()).then(|| {
                    format!(
                        "`points` has lost {}: every earlier point stays, with its `id`; settle \
                         one that no longer matters",
                        lost.join(", ")
                    )
                })
            }
            StepResult::Code { answers, .. } if self.fixes_reviewed(id) => self.book.fault(answers),
            _ => None,
        }
    }

    fn run_with(&self, kind: ResultKind) -> Option<(&PipeStep, &StepRun)> {
        let id = self.step_with(kind)?;
        Some((self.scheme.step(&id)?, self.steps.get(&id)?))
    }

    /// The step that proposes the solution.
    pub fn solution_step(&self) -> Option<(&PipeStep, &StepRun)> {
        self.run_with(ResultKind::Solution)
    }

    /// The step that brings the analytics, in a task that ends in them.
    pub fn research_step(&self) -> Option<(&PipeStep, &StepRun)> {
        self.run_with(ResultKind::Research)
    }

    pub fn research(&self) -> Option<&Research> {
        match &self.research_step()?.1.result {
            Some(StepResult::Research(research)) => Some(research),
            _ => None,
        }
    }

    /// Its steps are not those for the task as it is now, and nothing is approved
    /// yet: it leads nowhere until it is made anew.
    pub fn is_other_kind(&self) -> bool {
        self.is_not_for(self.issue.kind)
    }

    /// The same of a task that is of `kind`, whatever it was when last seen.
    pub fn is_not_for(&self, kind: TaskKind) -> bool {
        let approval = self.approval_step();
        !approval.is_some_and(|s| self.is(&s.id, PipeState::Done))
            && kind.ends_in_research() != self.research_step().is_some()
    }

    /// The step whose result the user approves.
    pub fn proposal_step(&self) -> Option<(&PipeStep, &StepRun)> {
        self.solution_step().or_else(|| self.research_step())
    }

    /// The last solution, approved or not.
    pub fn proposed(&self) -> Option<&Solution> {
        match &self.solution_step()?.1.result {
            Some(StepResult::Solution(solution)) => Some(solution),
            _ => None,
        }
    }

    /// Why the rule has not accepted the solution there is.
    pub fn hold(&self) -> Option<Hold> {
        let hold = self.factory.as_ref()?.hold.as_ref()?;
        factory::still(hold, self.proposed()?, self.discussed)
    }

    /// The approval, when it waits for the user.
    pub fn open_approval(&self) -> Option<String> {
        let approval = self.approval_step()?;
        self.is(&approval.id, PipeState::NeedsYou)
            .then(|| approval.id.clone())
    }

    pub fn approval_step(&self) -> Option<&PipeStep> {
        let mut steps = self.scheme.steps.iter();
        steps.find(|s| s.kind == PipeKind::Approval)
    }

    /// Who approves the solution that has led to the approval.
    fn who_approves(&self) -> Approver {
        if self.is_other_kind() {
            return Approver::User(None);
        }
        let Some(handed) = self.factory.as_ref().filter(|h| h.hold.is_none()) else {
            return Approver::User(None);
        };
        let Some((_, step)) = self.solution_step() else {
            return Approver::User(None);
        };
        // What is being said in the Architect's chat may change the solution.
        if self.paused || self.issue.is_done() || step.live.turn_to_come() {
            return Approver::Later;
        }
        let hold = match self.proposed() {
            Some(solution) => factory::hold_of(solution, handed, self.analysis_at)
                .or(self.discussed.then_some(Hold::Discussed)),
            None => Some(Hold::NotListed),
        };
        hold.map_or(Approver::Rule, |hold| Approver::User(Some(hold)))
    }

    /// The end of a check of the rule: whether what it has found is about the
    /// solution there is, and still counts.
    fn end_check(&mut self, version: u32, check: u32) -> bool {
        let Some(id) = self.approval_step().map(|s| s.id.clone()) else {
            return false;
        };
        let led_to = self.led_to(&id);
        let Some(s) = self.steps.get_mut(&id).filter(|s| s.awaits(check)) else {
            return false;
        };
        s.live.checking = false;
        led_to && version == self.solution_version && self.who_approves() == Approver::Rule
    }

    fn step_mut(&mut self, id: &str) -> Result<&mut StepRun, String> {
        self.steps
            .get_mut(id)
            .ok_or_else(|| format!("There is no step `{id}`"))
    }

    fn step_of(&mut self, chat: &str) -> Option<(String, &mut StepRun)> {
        let id = self.chat_step(chat)?.to_string();
        let step = self.steps.get_mut(&id)?;
        Some((id, step))
    }

    fn handle(&mut self, event: Event, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        match event {
            Event::Began { step, chat } => {
                // Told as an error, so that the task is not sent to the chat.
                if self.is_review(&step)
                    || !self.scheme.step(&step).is_some_and(|s| self.can_start(s))
                {
                    return Err(format!("The step `{step}` cannot start now"));
                }
                let s = self.step_mut(&step)?;
                s.chat = Some(chat);
                s.ran.clear();
                s.started_at.get_or_insert(now);
                s.set(PipeState::Working, None);
                // The first message follows, with all that is owed.
                s.owe(Owed::Task);
                s.works_on = None;
                self.look_at_commits(&step, actions);
            }
            Event::StartFailed { step, message } => {
                if self.scheme.step(&step).is_some_and(|s| self.can_start(s)) {
                    let s = self.step_mut(&step)?;
                    s.need(&step, Why::Failed { message }, actions);
                }
            }
            Event::Sent { chat, taken, what } => {
                if let Some((_, s)) = self.step_of(&chat) {
                    let Taken { message: id, turn } = taken;
                    s.live.letters.push(Letter { id, turn, what });
                }
            }
            Event::Stopping { chat, turn } => {
                if let Some((_, s)) = self.step_of(&chat) {
                    if turn > s.live.ended {
                        s.live.stopping = Some(turn);
                    } else {
                        // It was over before the stop: no end will settle these.
                        let letters = std::mem::take(&mut s.live.letters);
                        s.told_in_vain(&letters, false);
                    }
                }
            }
            Event::TurnStarted { chat, turn } => self.turn_started(&chat, turn, now, actions),
            Event::TurnEnded(end) => self.turn_ended(end, now, actions),
            Event::ReviewBegan { step, tokens } => {
                self.review_began(&step, tokens, now, actions)?;
            }
            Event::LoopOn { tokens } => self.loop_on(tokens)?,
            Event::ReviewStage {
                step,
                check,
                repo,
                stage,
            } => {
                let s = self.step_mut(&step)?;
                if s.awaits(check) {
                    s.live.stage = Some((repo, stage));
                }
            }
            Event::ReviewEnded {
                step,
                check,
                outcome,
            } => self.review_ended(&step, check, outcome, now, actions)?,
            Event::SkipReview { step } => self.skip_review(&step, now, actions)?,
            Event::CheckAgain => {
                if !self.is_ready() {
                    return Err("The task is not ready".into());
                }
                // Other commits make the checks anew: see `settle_checks`.
                actions.push(Action::ReadCommits);
            }
            Event::Disputes { fix } => self.settle_disputes(&fix, now, actions)?,
            Event::ChatGone { chat } => _ = self.chat_gone(&chat, now),
            Event::ChatMissing { chat } => {
                if let Some(id) = self.chat_gone(&chat, now) {
                    actions.push(notify(News::NeedsYou, &id));
                }
            }
            Event::NotTaken { chat, error } => self.not_taken(&chat, error, now, actions),
            Event::Clean {
                step,
                check,
                commits,
                touched,
            } => {
                if self.step_mut(&step)?.awaits(check) {
                    self.clean(&step, commits, touched, now, actions);
                }
            }
            Event::StoredDataSeen { step } => {
                let s = self.step_mut(&step)?;
                let Some(Why::StoredData { files }) = &s.why else {
                    return Err(format!("The step `{step}` asks nothing about stored data"));
                };
                let files = files.clone();
                if s.owed.is_empty() {
                    s.finish(now);
                } else {
                    // A test plan came while the user looked.
                    self.resume(&step, now, actions);
                }
                self.seen_data.extend(files);
            }
            Event::Commits(commits, touched) => self.come_beside(commits, touched, actions),
            Event::Dirty { step, check, repos } => {
                let edits = self.edits(&step);
                let s = self.step_mut(&step)?;
                if !s.awaits(check) {
                    return Ok(());
                }
                if !edits {
                    let message =
                        format!("Files changed while it worked, in: {}", repos.join(", "));
                    s.check_anew();
                    s.need(&step, Why::Failed { message }, actions);
                    return Ok(());
                }
                if s.dirty < SEND_BACK {
                    s.dirty += 1;
                    s.owe(Owed::Uncommitted(repos));
                    self.resume(&step, now, actions);
                } else {
                    let message = format!("There are uncommitted changes in: {}", repos.join(", "));
                    s.need(&step, Why::Failed { message }, actions);
                }
            }
            Event::CheckFailed {
                step,
                check,
                message,
            } => {
                let s = self.step_mut(&step)?;
                if s.awaits(check) {
                    s.need(&step, Why::Failed { message }, actions);
                }
            }
            Event::Approved {
                version,
                places,
                picks,
            } => {
                let solution = self.to_approve(version)?.clone();
                let first = self.approved.is_none();
                self.approve(solution, places, &picks, now, actions)?;
                if first {
                    self.take_on(now, actions)?;
                }
            }
            Event::ResearchAccepted { version } => self.accept_research(version, now, actions)?,
            Event::HandOver => self.hand_over(now, actions)?,
            Event::Accepted {
                version,
                check,
                places,
            } => {
                if self.end_check(version, check)
                    && let Some(solution) = self.proposed().cloned()
                {
                    self.approve(solution, places, &[], now, actions)?;
                }
            }
            Event::NotAccepted {
                version,
                check,
                hold,
            } => {
                if self.end_check(version, check)
                    && let Some(handed) = &mut self.factory
                {
                    handed.hold = Some(hold);
                }
            }
            Event::ChangeDecision {
                version,
                decision,
                option,
            } => self.change_decision(version, decision, option, actions)?,
            Event::SentBack { comment } => {
                if comment.trim().is_empty() {
                    return Err("Say what should be different".into());
                }
                let solution = self
                    .open_approval()
                    .and_then(|_| Some(self.proposal_step()?.0.id.clone()))
                    .ok_or("Nothing waits for an approval")?;
                self.user_said(&solution, Owed::SentBack(comment), now, actions)?;
                self.discussed = true;
            }
            Event::ReposAdded { step, places } => {
                let asked = self.asked_for_repos(&step)?;
                if !asked
                    .iter()
                    .all(|r| places.iter().any(|p| p.repo == r.name))
                {
                    return Err(format!("The step `{step}` asks for other repositories"));
                }
                let repos = places.iter().map(|p| p.repo.clone()).collect();
                self.add_places(places);
                self.user_said(&step, Owed::ReposAdded(repos), now, actions)?;
            }
            Event::ReposRefused { step, comment } => {
                self.asked_for_repos(&step)?;
                self.user_said(&step, Owed::ReposRefused(comment), now, actions)?;
            }
            Event::OfferDropped => {
                self.offered.take().ok_or("No new solution is offered")?;
            }
            Event::SendFindings { step } => self.send_findings(&step, now, actions)?,
            Event::AcceptFindings { step } => self.accept_findings(&step, now)?,
            Event::Pause => {
                self.paused = true;
                self.left_board = false;
            }
            Event::LeftBoard => {
                self.left_board |= !self.paused;
                self.paused = true;
            }
            Event::File => {
                if !self.is_ready() {
                    return Err("The task is not ready".into());
                }
                self.filed = Some(true);
            }
            Event::Continue => self.go_on(now, actions)?,
            Event::Stop => {
                self.paused = true;
                self.left_board = false;
                // A discussion of a step that is done is stopped as well.
                let runs = |s: &StepRun| s.state == PipeState::Working || s.live.goes_on();
                for id in self.ids(runs) {
                    let s = self.step_mut(&id)?;
                    if s.chat.is_none() {
                        s.close_turn(now);
                    }
                    s.stop(actions);
                    if s.state == PipeState::Working {
                        s.set(PipeState::Interrupted, Some(Why::Stopped));
                    }
                }
            }
            Event::Retry { step } => self.retry(&step, now, actions)?,
            Event::Tick => {
                if !self.paused {
                    let over = |s: &StepRun| matches!(s.why, Some(Why::Limit { until, .. }) if until <= now);
                    for id in self.ids(over) {
                        self.resume(&id, now, actions);
                    }
                }
            }
            Event::Restarted => self.restarted(now, actions),
            Event::AnalysisRedone { at } => self.analysis_redone(at, actions),
            Event::Heard { step } => self.step_mut(&step)?.live.silent = false,
            Event::Silent { step } => {
                let s = self.step_mut(&step)?;
                if s.state != PipeState::Working {
                    return Ok(());
                }
                let to_come = s.live.turn_to_come();
                if !to_come && s.live.background {
                    // Perhaps a server that never ends: what the agent said last
                    // is for the user to read.
                    s.need(&step, Why::Question, actions);
                } else if to_come && !s.live.silent {
                    s.live.silent = true;
                    actions.push(notify(News::Silent, &step));
                }
            }
        }
        Ok(())
    }

    fn go_on(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        self.paused = false;
        self.left_board = false;
        for id in self.ids(StepRun::stands) {
            self.step_mut(&id)?.start_counting_again();
            self.resume(&id, now, actions);
        }
        Ok(())
    }

    /// Nothing is made for it: the run is ready.
    fn accept_research(
        &mut self,
        version: u32,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        if self.is_other_kind() {
            return Err(OTHER_KIND.into());
        }
        let approval = self.open_approval().filter(|_| self.research().is_some());
        let approval = approval.ok_or("No research waits for you")?;
        if version != self.solution_version {
            return Err("The research has changed: look at the new one".into());
        }
        self.step_mut(&approval)?.finish(now);
        // The user has seen the warning beside it.
        self.task_changed = false;
        self.take_on(now, actions)
    }

    /// The user's first approval is a hand-over too: there is no other way to have
    /// the code written.
    fn take_on(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        if self.enter_factory(now) {
            self.go_on(now, actions)?;
        }
        Ok(())
    }

    /// Whether it was not there yet. One handed over before there was a loop of
    /// fixes has it from now on.
    fn enter_factory(&mut self, now: i64) -> bool {
        let first = self.factory.is_none();
        let handed = self.factory.get_or_insert(HandOver {
            at: now,
            analysis_at: self.analysis_at,
            hold: None,
            fixes: true,
        });
        handed.fixes = true;
        first
    }

    fn hand_over(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        if self.approved.is_some() {
            return Err(APPROVED.into());
        }
        let first = self.enter_factory(now);
        if first
            && self.research_step().is_none()
            && let Some(approval) = self.open_approval()
        {
            // The rule looks at it first.
            self.step_mut(&approval)?.set(PipeState::Waiting, None);
        }
        self.go_on(now, actions)?;
        let older = self.proposed().is_some_and(|s| s.decisions.is_none());
        let architect = self.step_with(ResultKind::Solution);
        // One that was discussed is the user's, whatever it lists.
        let ask = first && older && !self.discussed;
        if let Some(id) = architect.filter(|id| ask && self.is(id, PipeState::Done)) {
            let s = self.step_mut(&id)?;
            s.start_counting_again();
            s.owe(Owed::ListDecisions);
            self.resume(&id, now, actions);
        }
        Ok(())
    }

    /// In the order of the scheme.
    fn ids(&self, wanted: impl Fn(&StepRun) -> bool) -> Vec<String> {
        self.scheme
            .steps
            .iter()
            .filter(|s| self.steps.get(&s.id).is_some_and(&wanted))
            .map(|s| s.id.clone())
            .collect()
    }

    /// What follows from the states by itself, after every event.
    fn settle(&mut self, now: i64, actions: &mut Vec<Action>) {
        self.settle_checks(now, actions);
        if !self.paused {
            for id in
                self.ids(|s| s.state == PipeState::Waiting && !s.owed.is_empty() && !s.owes_task())
            {
                if self.led_to(&id) {
                    self.resume(&id, now, actions);
                }
            }
        }
        self.settle_found(now, actions);
        let approver = self.who_approves();
        let version = self.solution_version;
        for step in self.scheme.steps.clone() {
            let led_to = self.led_to(&step.id);
            let Some(s) = self.steps.get_mut(&step.id) else {
                continue;
            };
            match (&step.kind, s.state) {
                (PipeKind::Approval, PipeState::Waiting) if led_to => match &approver {
                    Approver::Later => {}
                    // A check of an older solution ends first.
                    Approver::Rule if s.live.checking => {}
                    Approver::Rule => {
                        s.started_at.get_or_insert(now);
                        s.check += 1;
                        s.live.checking = true;
                        let check = s.check;
                        actions.push(Action::Accept { version, check });
                    }
                    Approver::User(hold) => {
                        s.started_at.get_or_insert(now);
                        s.set(PipeState::NeedsYou, Some(Why::Approval));
                        if let (Some(handed), Some(_)) = (&mut self.factory, hold) {
                            handed.hold = hold.clone();
                        }
                        actions.push(notify(News::Approval, &step.id));
                    }
                },
                (PipeKind::Approval, PipeState::NeedsYou) if !led_to => {
                    s.set(PipeState::Waiting, None);
                }
                (PipeKind::Ready, PipeState::Waiting) if led_to => {
                    s.started_at.get_or_insert(now);
                    s.finish(now);
                    self.seen = false;
                    self.filed = Some(false);
                    actions.push(notify(News::Ready, &step.id));
                }
                (PipeKind::Ready, PipeState::Done) if !led_to => {
                    s.set(PipeState::Waiting, None);
                }
                _ => {}
            }
        }
    }

    /// A step that works in the worktrees has brought its result, and everything
    /// is committed.
    fn clean(
        &mut self,
        id: &str,
        commits: Commits,
        touched: Vec<Touched>,
        now: i64,
        actions: &mut Vec<Action>,
    ) {
        let checks = self.checks_tests(id);
        let before = std::mem::replace(&mut self.commits, commits.clone());
        if self.looks_for_data(id) {
            self.scanned = commits.clone();
        }
        let touched = self.unseen(id, touched);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if !checks {
            if touched.is_empty() {
                s.finish(now);
            } else {
                s.need(id, Why::StoredData { files: touched }, actions);
            }
            return;
        }
        let before = s.works_on.take().unwrap_or(before);
        if before != commits {
            let moved = commits
                .iter()
                .filter(|(repo, at)| before.get(*repo) != Some(at));
            let moved: Vec<_> = moved.map(|(repo, _)| repo.as_str()).collect();
            let message = format!("New commits came while it worked, in: {}", moved.join(", "));
            s.check_anew();
            return s.need(id, Why::Failed { message }, actions);
        }
        s.checked = commits;
        self.conclude(id, now, actions);
    }

    /// The files the user has to look at before the code of this step is run.
    fn unseen(&self, id: &str, mut touched: Vec<Touched>) -> Vec<Touched> {
        let was_seen = |t: &Touched| {
            let mut seen = self.seen_data.iter();
            seen.any(|s| s.repo == t.repo && s.file == t.file)
        };
        touched.retain(|t| self.looks_for_data(id) && !was_seen(t));
        touched
    }

    /// The commits as they were read for the checks. Those made beside the pipeline
    /// may change stored data as well: then the checks wait.
    fn come_beside(
        &mut self,
        commits: Commits,
        touched: Result<Vec<Touched>, String>,
        actions: &mut Vec<Action>,
    ) {
        let done = self.ids(|s| s.state == PipeState::Done);
        let Some(code) = done.into_iter().rfind(|id| self.looks_for_data(id)) else {
            return self.look_from(commits, actions);
        };
        let why = match touched {
            Ok(touched) => {
                self.scanned = commits.clone();
                let files = self.unseen(&code, touched);
                (!files.is_empty()).then_some(Why::StoredData { files })
            }
            Err(message) => Some(Why::Failed { message }),
        };
        match (why, self.steps.get_mut(&code)) {
            (Some(why), Some(s)) => {
                self.commits = commits;
                s.need(&code, why, actions);
            }
            _ => self.look_from(commits, actions),
        }
    }

    fn look_at_commits(&self, id: &str, actions: &mut Vec<Action>) {
        if self.checks_tests(id) {
            actions.push(Action::ReadCommits);
        }
    }

    /// A step that has begun is told the plan that was just made or changed; the
    /// first message names it by itself.
    fn deliver_plan(&mut self, from: &str, actions: &mut Vec<Action>) {
        if let Some(check) = self.step_with(ResultKind::TestCheck)
            && let Some(s) = self.steps.get_mut(&check)
            && s.why != Some(Why::ChatDeleted)
        {
            s.check_anew();
            s.put_off(actions);
        }
        for step in self.scheme.steps.clone() {
            let Some(s) = self.steps.get_mut(&step.id) else {
                continue;
            };
            let told = step.receives().iter().any(|id| id == from);
            if !told || s.chat.is_none() || s.why == Some(Why::ChatDeleted) {
                continue;
            }
            s.start_counting_again();
            s.owe(Owed::TestPlan);
            match s.state {
                PipeState::Working => self.tell(&step.id, actions),
                // `settle` tells it.
                PipeState::Done => s.set(PipeState::Waiting, None),
                // It has a question, or stands: Continue tells it.
                _ => {}
            }
        }
    }

    /// Tells a step what it is owed, or else to go on, as soon as it may.
    fn resume(&mut self, id: &str, now: i64, actions: &mut Vec<Action>) {
        let (led_to, holds) = (self.led_to(id), self.holds(id));
        let review = self.is_review(id);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if review {
            // It begins anew: the runner has a place for it, or not yet.
            s.set(PipeState::Waiting, None);
        } else if holds && led_to {
            // Its agent has nothing to add.
            self.conclude(id, now, actions);
        } else if s.live.stopping.is_some() {
            // A message sent now would be given back: `turn_ended` calls again.
            s.set(PipeState::Working, None);
        } else if s.owes_task() {
            // Started anew, in the same chat.
            s.set(PipeState::Waiting, None);
        } else if !led_to {
            // A step before it was opened again, and two may not change files
            // at once. `settle` calls again.
            s.set(PipeState::Waiting, None);
            if s.owed.is_empty() {
                s.owe(Owed::GoOn);
            }
        } else {
            self.tell(id, actions);
        }
    }

    /// Sends what is owed and not on its way, in the middle of a turn too.
    fn tell(&mut self, id: &str, actions: &mut Vec<Action>) {
        let Some(s) = self.steps.get(id) else {
            return;
        };
        // Told once the stopped turn has ended; and nothing makes sense before the
        // task, which only the runner sends.
        if s.live.stopping.is_some() || (s.owes_task() && !s.is_told(&Owed::Task)) {
            return;
        }
        let untold = s.untold();
        // The turn that reads it is still to come.
        let on_its_way = untold.is_empty() && !s.owed.is_empty();
        if s.state != PipeState::Working || untold.contains(&Owed::Recheck) {
            self.look_at_commits(id, actions);
        }
        let anew = untold.contains(&Owed::Recheck);
        let mut text = prompts::owed(self, id, &untold);
        if text.is_empty() {
            text = prompts::go_on();
        }
        if let Some(s) = self.steps.get_mut(id) {
            s.set(PipeState::Working, None);
            if anew {
                s.forget_check();
                s.works_on = None;
            }
            if !on_its_way {
                s.message(text, untold, actions);
            }
        }
    }

    /// The step goes on with an answer of the user's.
    fn user_said(
        &mut self,
        id: &str,
        what: Owed,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let s = self.step_mut(id)?;
        s.start_counting_again();
        if matches!(what, Owed::ReposAdded(_)) {
            // They are among the worktrees a new chat is told; what was refused
            // before no longer holds.
            for told in [&mut s.said, &mut s.owed] {
                told.retain(|o| !matches!(o, Owed::ReposRefused(_)));
            }
        } else {
            s.said.push(what.clone());
        }
        s.owe(what);
        self.resume(id, now, actions);
        Ok(())
    }

    fn turn_started(&mut self, chat: &str, turn: u64, now: i64, actions: &mut Vec<Action>) {
        let Some((id, _)) = self.step_of(chat) else {
            return;
        };
        let (reopens, led_to) = (self.uses_places(&id), self.led_to(&id));
        let proposes = self.solution_step().is_some_and(|(s, _)| s.id == id);
        let holds = led_to && self.holds(&id);
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        s.live.turn_since.get_or_insert(now);
        // What was found before this turn no longer holds.
        s.live.checking = false;
        // Claude wakes by itself when its background work is over.
        let woken = std::mem::take(&mut s.live.background);
        let no_letter = s.live.letters.iter().all(|l| l.turn != turn);
        let by_user = !woken && no_letter;
        // However the turn ends: only another solution takes it back. The user may
        // write beside background work too, so a wake counts as well.
        self.discussed |= proposes && no_letter && s.result.is_some();
        if s.live.stopping.is_some() {
            return;
        }
        match s.state {
            PipeState::Working => return,
            // It has nothing to do yet, or a step before it works again.
            PipeState::Waiting if s.owed.is_empty() || !led_to => return,
            PipeState::Done if !reopens => {
                // A discussion: the result stays.
                if by_user {
                    s.start_counting_again();
                }
                return;
            }
            PipeState::Done => s.reopened = true,
            // Its result stands: after a remark the files are looked at again.
            PipeState::NeedsYou if matches!(s.why, Some(Why::StoredData { .. })) => {
                s.reopened = true;
            }
            _ => {}
        }
        if by_user {
            s.start_counting_again();
        }
        s.set(PipeState::Working, None);
        // The user has told it to go on.
        if s.owed == [Owed::GoOn] || holds {
            s.owed.clear();
        }
        // Else it stays owed: what it says would set the step to work beside
        // the one before it.
        let tell = led_to && !s.owed.is_empty();
        self.look_at_commits(&id, actions);
        if tell {
            self.tell(&id, actions);
        }
    }

    fn turn_ended(&mut self, end: TurnEnd, now: i64, actions: &mut Vec<Action>) {
        let solves = self.step_with(ResultKind::Solution);
        let Some((id, s)) = self.step_of(&end.chat) else {
            return;
        };
        s.close_turn(now);
        // Also after a request the user denied, which stops only the turn.
        s.live.background = end.background;
        s.tokens += end.tokens;
        let worked = end.tokens > 0;
        s.live.ended = end.turn;
        let letters = s.settle_letters(&end);
        let ours = |id: &String| letters.iter().any(|l| l.id == *id);
        let by_user = |a: &TurnAnswer| a.read.iter().any(|id| !ours(id));
        // A remark about the solution that is there, however the turn ended:
        // only another solution takes it back.
        let proposes = solves.as_deref() == Some(id.as_str());
        self.discussed |= proposes && s.result.is_some() && end.answers.iter().any(by_user);
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        let read = |l: &&Letter| end.answers.iter().any(|a| a.read.contains(&l.id));
        if end.stopped || end.error.is_some() {
            s.told_in_vain(&letters, worked);
        } else {
            for letter in letters.iter().filter(read) {
                s.owed.retain(|o| !letter.what.contains(o));
            }
        }
        // One of the user's own is theirs to send again: it is no letter.
        let mut unread = letters.iter().filter(|l| !read(l));
        s.live.lost |= unread.any(|l| l.what.iter().any(|w| s.owed.contains(w)));
        if let Some(turn) = s.live.stopping {
            // One of an earlier turn was on its way when jirmux stopped the chat.
            if turn <= end.turn {
                s.live.stopping = None;
                // Continue was faster than the end.
                if s.state == PipeState::Working {
                    self.resume(&id, now, actions);
                }
            }
            return;
        }
        // Those that told something new.
        let news: Vec<_> = letters
            .iter()
            .filter(|l| l.what.iter().any(Owed::is_news))
            .map(|l| l.id.as_str())
            .collect();
        let state = s.state;
        let Some(kind) = self.result_kind(&id) else {
            return;
        };
        // Turns that join end at once: a remark may come after the solution.
        // Nor does the same solution, said again, answer it.
        let mut block = block_of(&end.answers, kind, &news);
        let mut answers = end.answers.iter();
        let made = answers.any(|a| read_block(&a.text, kind) == block);
        let remarked = proposes && made && answers.any(by_user);
        if state == PipeState::Working && self.checks_tests(&id) {
            self.note_commands(&id, &end.answers, &news);
        }
        if let Block::Result(result) = &block
            && let Some(fault) = self.fault(&id, result)
        {
            block = Block::Bad(fault);
        }
        match state {
            PipeState::Working if end.stopped => {
                if self.holds(&id) {
                    self.conclude(&id, now, actions);
                } else if let Some(s) = self.steps.get_mut(&id) {
                    s.set(PipeState::NeedsYou, Some(Why::Stopped));
                }
            }
            PipeState::Working => match end.error {
                Some(e) => self.failed(&id, e, now, actions),
                None => self.answered(&id, block, now, actions),
            },
            _ if end.stopped => {}
            PipeState::Done => match block {
                // Nobody sends the step anything again: what was said before the
                // failure counts, as if the user had written after its end.
                Block::Bad(_) if end.error.is_some() => {}
                block => self.discussed(&id, block, actions),
            },
            _ if end.error.is_some() => {}
            // The user wrote to a step that a step before it holds up.
            PipeState::Waiting => {
                // A check that is put off goes on by itself.
                if block == Block::None
                    && !self.awaits_plan(&id)
                    && !self.checks_tests(&id)
                    && let Some(s) = self.steps.get_mut(&id)
                {
                    s.need(&id, Why::Question, actions);
                }
            }
            _ => {}
        }
        self.discussed |= remarked;
    }

    /// Those from before the answer that has read of a change tell nothing.
    fn note_commands(&mut self, id: &str, answers: &[TurnAnswer], news: &[&str]) {
        let agent = self.scheme.agent_of(id, &self.agents);
        let commands = agent.map_or(&[][..], |a| &a.commands);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let changed = |a: &TurnAnswer| a.read.iter().any(|id| news.contains(&id.as_str()));
        let from = answers.iter().rposition(changed);
        if from.is_some() {
            s.ran.clear();
        }
        let since = &answers[from.unwrap_or(0)..];
        for ran in since.iter().flat_map(|a| &a.ran) {
            evidence::note(&mut s.ran, ran, commands);
        }
    }

    /// Once by itself; then the user is asked.
    fn try_again(&mut self, id: &str, message: String, now: i64, actions: &mut Vec<Action>) {
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if s.retried {
            return s.need(id, Why::Failed { message }, actions);
        }
        s.retried = true;
        self.resume(id, now, actions);
    }

    fn failed(&mut self, id: &str, e: ChatError, now: i64, actions: &mut Vec<Action>) {
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        match e.code.as_str() {
            "limit" => s.limited(e.resets_at, e.limit, now),
            "died" | "error" => self.try_again(id, e.message, now, actions),
            _ => s.need(id, Why::Failed { message: e.message }, actions),
        }
    }

    /// A turn of a working step ended well.
    fn answered(&mut self, id: &str, block: Block, now: i64, actions: &mut Vec<Action>) {
        let uses_places = self.uses_places(id);
        let (awaits_plan, holds) = (self.awaits_plan(id), self.holds(id));
        let kind = self.result_kind(id);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        // Whatever is owed, a question is the user's to read, unless a message is
        // on its way: the turn that reads it says how things stand. An end that
        // would take the step further has to know all but what it answers itself.
        let further = matches!(block, Block::NeedsRepos(_) | Block::Result(_));
        if !further && !s.live.letters.is_empty() {
            return;
        }
        if further {
            s.owed.retain(Owed::is_news);
            if !s.owed.is_empty() {
                return self.resume(id, now, actions);
            }
        } else if std::mem::take(&mut s.live.lost) && !s.untold().is_empty() {
            let why = "The agent did not get a message of jirmux";
            return self.try_again(id, why.into(), now, actions);
        }
        match block {
            // A question about what the check has found changes nothing of it.
            Block::None if holds => return self.conclude(id, now, actions),
            // The user's remark is answered, whatever runs beside it.
            Block::None if s.reopened => {}
            // The turn that follows it says how it went.
            Block::None if s.live.background => return,
            Block::None => return s.need(id, Why::Question, actions),
            Block::Bad(e) if s.bad_blocks < SEND_BACK => {
                s.bad_blocks += 1;
                s.owe(Owed::BadBlock(e));
                return self.resume(id, now, actions);
            }
            // More than its form may be wrong.
            Block::Bad(e)
                if matches!(
                    kind,
                    Some(ResultKind::Research | ResultKind::TestPlan | ResultKind::TestCheck)
                ) =>
            {
                let message = format!("The result cannot be taken: {e}");
                return s.need(id, Why::Failed { message }, actions);
            }
            Block::Bad(_) => return s.need(id, Why::NoBlock, actions),
            Block::NeedsRepos(repos) => {
                // More than a remark of the user's: it has to report again.
                s.reopened = false;
                return s.need(id, Why::Repos { repos }, actions);
            }
            Block::Result(result) => {
                s.bad_blocks = 0;
                self.take_result(id, result, actions);
            }
        }
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if awaits_plan {
            // It is told the plan, and reports again.
            s.reopened = false;
            s.set(PipeState::Waiting, None);
        } else if uses_places {
            s.check += 1;
            s.live.checking = true;
            actions.push(Action::CheckClean {
                step: id.to_string(),
                check: s.check,
            });
        } else {
            s.finish(now);
        }
    }

    /// A turn in the chat of a step that stays done.
    fn discussed(&mut self, id: &str, block: Block, actions: &mut Vec<Action>) {
        // One that works in the worktrees does not stay done: this end came alone.
        if self.uses_places(id) {
            return;
        }
        let researches = self.research_step().is_some_and(|(step, _)| step.id == id);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        match block {
            Block::Bad(e) if s.bad_blocks < SEND_BACK => {
                s.bad_blocks += 1;
                // Not owed: nothing is told again to a step that is done.
                s.message(prompts::bad_block(&e), Vec::new(), actions);
            }
            Block::Result(result) => {
                s.bad_blocks = 0;
                self.take_result(id, result, actions);
            }
            // What was agreed is not in the one on the card.
            Block::Bad(e) if researches => {
                let message = format!("The result cannot be taken: {e}");
                s.need(id, Why::Failed { message }, actions);
                if self.open_approval().is_none() {
                    self.open_again();
                }
            }
            _ => {}
        }
    }

    fn take_result(&mut self, id: &str, mut result: StepResult, actions: &mut Vec<Action>) {
        let approval = self.open_approval();
        if let (StepResult::TestCheck(check), Some(plan)) = (&mut result, self.test_plan()) {
            check.name_points(plan);
        }
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let last = s.result.replace(result.clone());
        let made_at = s.last_turn;
        // Not known to hold until the commits were looked at.
        s.checked.clear();
        s.accepted = false;
        let solution = match result {
            StepResult::Solution(solution) => solution,
            StepResult::Research(_) => {
                if last.as_ref() != Some(&result) {
                    self.solution_version += 1;
                    match approval {
                        Some(approval) => actions.push(notify(News::Approval, &approval)),
                        // Nothing was built on the one that was accepted.
                        None => self.open_again(),
                    }
                }
                return;
            }
            StepResult::Code { answers, .. } => {
                if self.fixes_reviewed(id) {
                    self.book.answer(&answers);
                }
                return;
            }
            StepResult::TestPlan(plan) => {
                if last != Some(StepResult::TestPlan(plan)) {
                    self.deliver_plan(id, actions);
                }
                return;
            }
            _ => return,
        };
        // The same solution said again is not a new one to approve.
        if self.approved.is_none() {
            if last != Some(StepResult::Solution(solution)) {
                self.solution_version += 1;
                self.discussed = false;
                if let Some(approval) = approval {
                    actions.push(notify(News::Approval, &approval));
                }
            }
        } else if self.approved.as_ref() == Some(&solution) {
            // Back to the approved one: nothing is left to offer.
            self.offered = None;
        } else {
            // The same one may be offered again, for a newer analysis.
            self.offered_at = made_at;
            if self.offered.as_ref() != Some(&solution) {
                self.solution_version += 1;
                self.offered = Some(solution);
                actions.push(notify(News::NeedsYou, id));
            }
        }
    }

    /// `settle` goes on from here.
    fn open_again(&mut self) {
        let approval = self.approval_step().map(|s| s.id.clone());
        if let Some(s) = approval.and_then(|id| self.steps.get_mut(&id)) {
            s.set(PipeState::Waiting, None);
        }
    }

    /// The step that has to do without it now, unless that was known.
    fn chat_gone(&mut self, chat: &str, now: i64) -> Option<String> {
        let (id, s) = self.step_of(chat)?;
        s.close_turn(now);
        s.live = Live {
            ended: s.live.ended,
            ..Live::default()
        };
        if s.state == PipeState::Done || s.why == Some(Why::ChatDeleted) {
            return None;
        }
        s.set(PipeState::NeedsYou, Some(Why::ChatDeleted));
        Some(id)
    }

    /// What it was to say stays owed.
    fn not_taken(&mut self, chat: &str, e: ChatError, now: i64, actions: &mut Vec<Action>) {
        let Some((id, s)) = self.step_of(chat) else {
            return;
        };
        if s.state == PipeState::Working {
            self.failed(&id, e, now, actions);
        }
    }

    /// The first solution, or a later one that is offered.
    fn approve(
        &mut self,
        solution: Solution,
        places: Vec<Place>,
        picks: &[Pick],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let kept = self.approved.as_ref();
        let kept = kept.map(|old| factory::carried(old, &self.choices, &solution));
        let kept = kept.unwrap_or_default().picks;
        self.choices = factory::choose(&solution, picks, &kept)?;
        let first = self.approved.replace(solution).is_none();
        self.add_places(places);
        if first {
            let approval = self.approval_step().map(|s| s.id.clone());
            let approval = approval.ok_or("The factory has no approval step")?;
            self.step_mut(&approval)?.finish(now);
        } else {
            self.offered = None;
            self.task_changed &= self.offered_at <= self.analysis_at;
            self.replace_solution(actions);
        }
        Ok(())
    }

    /// For the agents it is a new solution.
    fn change_decision(
        &mut self,
        version: u32,
        decision: u32,
        option: u32,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let solution = self.approved.as_ref();
        let solution = solution.ok_or("The solution is not approved yet")?;
        if self.offered.is_some() {
            return Err("First approve or drop the new solution".into());
        }
        if version != self.solution_version {
            return Err("The solution has changed: look at the new one".into());
        }
        let new = Choice {
            decision,
            option,
            by_user: true,
        };
        let known = factory::in_words(solution, &new).is_some();
        let taken = self.choices.iter_mut().find(|c| c.decision == decision);
        let taken = taken.filter(|_| known).ok_or("There is no such option")?;
        if taken.option == option {
            return Err("This option is already taken".into());
        }
        *taken = new;
        self.replace_solution(actions);
        Ok(())
    }

    /// Every step that has begun to change files starts from the new solution.
    /// Two may not do so at once, so a later one waits for those before it,
    /// even when that stops its work. The test plan is made anew too. Another `read`
    /// step past the approval is not told and does not run again, neither here nor
    /// when a step that writes code is opened again.
    fn replace_solution(&mut self, actions: &mut Vec<Action>) {
        self.book.whole = true;
        self.fixing = self.fixing.anew(self.analysis_at);
        if let Some(id) = self.review_step()
            && let Some(s) = self.steps.get_mut(&id)
        {
            // Of the same commits too: it was of another solution.
            s.forget_check();
        }
        let mut begun = self.ids(|s| s.chat.is_some());
        begun.retain(|id| self.edits(id) || self.result_kind(id) == Some(ResultKind::TestPlan));
        for id in &begun {
            let before = self.scheme.ancestors(id);
            let first = !begun.iter().any(|b| before.contains(b));
            let Some(s) = self.steps.get_mut(id) else {
                continue;
            };
            s.result = None;
            s.reopened = false;
            s.start_counting_again();
            if s.why == Some(Why::ChatDeleted) {
                // A new chat will be told everything.
                continue;
            }
            s.owed.retain(|o| !matches!(o, Owed::BadBlock(_)));
            s.owe(Owed::Solution);
            match (s.state, &s.why) {
                (PipeState::Working, _) if first => self.tell(id, actions),
                (PipeState::Working, _) => {
                    s.stop(actions);
                    s.set(PipeState::Waiting, None);
                }
                (PipeState::Interrupted, Some(Why::Limit { .. })) if first => {}
                // `settle` tells it, now or when its turn comes.
                _ => s.set(PipeState::Waiting, None),
            }
        }
    }

    /// One already there keeps the commit it started from.
    fn add_places(&mut self, places: Vec<Place>) {
        for place in places {
            match self.places.iter_mut().find(|p| p.repo == place.repo) {
                Some(there) if there.path == place.path => {}
                Some(there) => *there = place,
                None => self.places.push(place),
            }
        }
    }

    /// What the step waits for.
    pub fn asked_for_repos(&self, id: &str) -> Result<&[WantedRepo], String> {
        match self.steps.get(id).and_then(|s| s.why.as_ref()) {
            Some(Why::Repos { repos }) => Ok(repos),
            _ => Err(format!("The step `{id}` does not ask for a repository")),
        }
    }

    fn retry(&mut self, id: &str, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        let review = self.is_review(id);
        let unanswered = self.unanswered(id);
        let s = self.step_mut(id)?;
        match (s.state, &s.why) {
            (PipeState::NeedsYou, Some(Why::Repos { .. })) => {
                return Err(format!("The step `{id}` waits for a repository"));
            }
            (PipeState::NeedsYou, Some(Why::Approval)) => {
                return Err(format!("The step `{id}` waits for an approval"));
            }
            (PipeState::NeedsYou, _) if review && s.has_found() => {
                return Err("These commits are already reviewed".into());
            }
            (PipeState::NeedsYou, Some(Why::NoTokens)) => {
                return Err("The reviews have used the tokens they may".into());
            }
            (PipeState::NeedsYou | PipeState::Interrupted, _) => {}
            _ => return Err(format!("The step `{id}` has nothing to try again")),
        }
        s.start_counting_again();
        if s.has_found() {
            s.check_anew();
        }
        if !review && (s.chat.is_none() || s.why == Some(Why::ChatDeleted)) {
            s.chat = None;
            s.checked.clear();
            s.ran.clear();
            s.live = Live::default();
            s.reopened = false;
            // The first message names the analysis, the approved solution and
            // the worktrees by itself.
            s.owed
                .retain(|o| matches!(o, Owed::Uncommitted(_) | Owed::Findings(_)));
            if !s.owed.iter().any(|o| matches!(o, Owed::Findings(_))) {
                s.owed.extend(unanswered);
            }
            let said = s.said.iter().cloned();
            s.owed.splice(0..0, [Owed::Task].into_iter().chain(said));
            s.set(PipeState::Waiting, None);
        } else {
            self.resume(id, now, actions);
        }
        Ok(())
    }

    /// Nothing that went on in the chats has outlived jirmux. What a message has
    /// told is not saved: each may have been read.
    fn restarted(&mut self, now: i64, actions: &mut Vec<Action>) {
        for s in self.steps.values_mut() {
            s.live = Live::default();
            if s.chat.is_some() && s.state != PipeState::Done && !s.owed.is_empty() {
                s.owe(Owed::GoOn);
            }
        }
        for id in self.ids(|s| s.state == PipeState::Working) {
            let (review, uses_places) = (self.is_review(&id), self.uses_places(&id));
            let Some(s) = self.steps.get_mut(&id) else {
                continue;
            };
            // A review has asked nobody anything: it is begun anew, but not at every
            // start, as it costs much.
            let again = review && std::mem::replace(&mut s.restarted, true);
            if uses_places || self.paused || again {
                s.set(PipeState::Interrupted, Some(Why::Restarted));
            } else {
                self.resume(&id, now, actions);
            }
        }
    }

    fn analysis_redone(&mut self, at: i64, actions: &mut Vec<Action>) {
        if at <= self.analysis_at {
            return;
        }
        // Past the approval too: the same one is told at every start.
        self.analysis_at = at;
        let solution = self
            .step_with(ResultKind::Solution)
            .filter(|_| self.approved.is_none())
            .or_else(|| {
                let research = self.step_with(ResultKind::Research);
                research.filter(|_| !self.is_ready())
            });
        let Some(id) = solution else {
            self.task_changed = true;
            return;
        };
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        if s.chat.is_none() || s.why == Some(Why::ChatDeleted) {
            // The first message of the next one will name it.
            return;
        }
        s.start_counting_again();
        // A new one lists them.
        s.owed.retain(|o| *o != Owed::ListDecisions);
        s.owe(Owed::Analysis);
        match s.state {
            PipeState::Working => self.tell(&id, actions),
            PipeState::Interrupted => {}
            // `settle` tells it, unless the run is paused.
            _ => s.set(PipeState::Waiting, None),
        }
    }
}

/// Who a solution waits for.
#[derive(Debug, PartialEq)]
enum Approver {
    /// Nobody yet: the pipeline is paused, the task done, or its solution talked
    /// about.
    Later,
    /// jirmux, if the worktrees can be made by rule too.
    Rule,
    /// And why, if the rule says so for the first time.
    User(Option<Hold>),
}

/// The last block of the turns that ended together. An answer without one, as to
/// a remark of the user's, leaves the result before it as it is, just as when
/// it comes after the end; but one from before the answer that has read `news`,
/// the letters with something new, knows nothing of it.
fn block_of(answers: &[TurnAnswer], kind: ResultKind, news: &[&str]) -> Block {
    for answer in answers.iter().rev() {
        let block = read_block(&answer.text, kind);
        if block != Block::None || answer.read.iter().any(|id| news.contains(&id.as_str())) {
            return block;
        }
    }
    Block::None
}

fn notify(news: News, step: &str) -> Action {
    Action::Notify {
        news,
        step: step.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::pipeline::agents::AgentStore;
    use Action::{Accept, CheckClean, ReadCommits, Send, StopChat};
    use PipeState::{Done, Interrupted, NeedsYou, Waiting, Working};

    const QUESTION: &str = "Which of the two?";
    const BAD: &str = "```jirmux-result\n{\n```";
    const CODE: &str =
        "```jirmux-result\n{\"repos\": [{\"repo\": \"api\", \"done\": \"All\"}]}\n```";
    const NEEDS: &str =
        "```jirmux-result\n{\"needs_repos\": [{\"name\": \"web\", \"why\": \"the form\"}]}\n```";
    const TEXT: &str = "```jirmux-result\n{\"text\": \"Looks right\"}\n```";

    fn proposal(text: &str) -> String {
        format!(
            "```jirmux-result\n{{\"text\": \"{text}\", \"repos\": [{{\"name\": \"api\"}}], \"decisions\": []}}\n```"
        )
    }

    fn agents() -> Vec<Agent> {
        let tmp = tempfile::tempdir().unwrap();
        let store = AgentStore::new(tmp.path().to_path_buf());
        let list = store.list().unwrap();
        list.into_iter().map(|e| e.agent).collect()
    }

    fn run_of(scheme: Scheme) -> Run {
        let agents = agents();
        assert_eq!(scheme.check(&agents), Ok(()));
        let issue = Issue {
            key: "K-1".into(),
            summary: "Add a field".into(),
            ..Issue::default()
        };
        Run::new(issue, scheme, agents, 5, 10)
    }

    fn new_run() -> Run {
        run_of(Scheme::plain())
    }

    fn agent_step(id: &str, after: &[&str], agent: &str, result: ResultKind) -> PipeStep {
        PipeStep {
            id: id.into(),
            name: id.into(),
            after: after.iter().map(|a| a.to_string()).collect(),
            pos: [0, 0],
            kind: PipeKind::Agent {
                agent: agent.into(),
                task: "Do.".into(),
                access: None,
                result,
                receives: Vec::new(),
            },
        }
    }

    /// The default with more steps, `ready` after `last`.
    fn with(steps: Vec<PipeStep>, last: &[&str]) -> Run {
        let mut scheme = Scheme::plain();
        scheme.steps.extend(steps);
        let ready = scheme.steps.iter_mut().find(|s| s.id == "ready").unwrap();
        ready.after = last.iter().map(|a| a.to_string()).collect();
        run_of(scheme)
    }

    fn two_codes() -> Run {
        let second = agent_step("code2", &["code"], "implementer", ResultKind::Code);
        let mut run = with(vec![second], &["code2"]);
        approve_first(&mut run);
        run
    }

    fn end(chat: &str, text: &str) -> Event {
        Event::TurnEnded(TurnEnd {
            answers: vec![said(text)],
            tokens: 10,
            ..TurnEnd::of(chat)
        })
    }

    fn stopped(chat: &str) -> Event {
        Event::TurnEnded(TurnEnd {
            answers: vec![said("")],
            stopped: true,
            ..TurnEnd::of(chat)
        })
    }

    fn fail(chat: &str, code: &str, resets_at: Option<i64>) -> Event {
        Event::TurnEnded(TurnEnd {
            answers: vec![said("")],
            error: Some(ChatError {
                resets_at,
                ..ChatError::new(code, format!("it {code}"))
            }),
            ..TurnEnd::of(chat)
        })
    }

    fn started(chat: &str) -> Event {
        Event::TurnStarted {
            chat: chat.into(),
            turn: 0,
        }
    }

    fn place(repo: &str) -> Place {
        Place {
            repo: repo.into(),
            path: format!("/w/K-1/{repo}").into(),
            start: "abc".into(),
        }
    }

    fn said(text: &str) -> TurnAnswer {
        read_by(text, &[])
    }

    fn read_by(text: &str, read: &[&str]) -> TurnAnswer {
        TurnAnswer {
            text: text.into(),
            read: read.iter().map(|id| id.to_string()).collect(),
            ran: Vec::new(),
        }
    }

    /// As the runner has it with a chat that takes every message. An event about a
    /// turn is of the one after the last that ended, and its last answer has read
    /// all that was sent, but what was `LOST`, unless a test numbers them.
    fn ok(run: &mut Run, event: Event) -> Vec<Action> {
        let began = match &event {
            Event::Began { chat, .. } => Some(chat.clone()),
            _ => None,
        };
        let mut actions = untaken(run, event);
        if let Some(chat) = began {
            taken(run, &chat, 1 + ended(run, &chat));
        }
        for action in &mut actions {
            match action {
                Send { chat, what, .. } => {
                    // Taken out: the tests compare the texts.
                    let what = std::mem::take(what);
                    take(run, chat, 1 + ended(run, chat), what);
                }
                StopChat { chat } => {
                    let s = &run.steps[run.chat_step(chat).unwrap()];
                    let last = ended(run, chat) + u64::from(s.live.goes_on());
                    stops(run, chat, last);
                }
                _ => {}
            }
        }
        actions
    }

    /// `ok` without the answers to its actions: they are the test's to give.
    fn untaken(run: &mut Run, mut event: Event) -> Vec<Action> {
        if let Event::TurnStarted { chat, turn } = &mut event
            && *turn == 0
        {
            *turn = 1 + ended(run, chat);
        }
        if let Event::TurnEnded(end) = &mut event
            && end.turn == 0
        {
            end.turn = 1 + ended(run, &end.chat);
            let step = run.chat_step(&end.chat).map(|id| &run.steps[id]);
            let letters = step.map_or(&[][..], |s| &s.live.letters);
            if let Some(last) = end.answers.last_mut() {
                let read = letters.iter().map(|l| l.id.clone());
                last.read = read.filter(|id| id != LOST).collect();
            }
        }
        run.apply(event, 100).unwrap()
    }

    fn ended(run: &Run, chat: &str) -> u64 {
        run.chat_step(chat).map_or(0, |id| run.steps[id].live.ended)
    }

    /// The chat has taken all that is owed, for this turn.
    fn taken(run: &mut Run, chat: &str, turn: u64) {
        let what = run.steps[run.chat_step(chat).unwrap()].untold();
        take(run, chat, turn, what);
    }

    fn take(run: &mut Run, chat: &str, turn: u64, what: Vec<Owed>) {
        let letters = &run.steps[run.chat_step(chat).unwrap()].live.letters;
        let message = format!("{chat}-{turn}-{}", letters.len());
        sent(run, chat, message, turn, what);
    }

    fn sent(run: &mut Run, chat: &str, message: String, turn: u64, what: Vec<Owed>) {
        let (chat, taken) = (chat.to_string(), Taken { message, turn });
        let sent = Event::Sent { chat, taken, what };
        assert_eq!(run.apply(sent, 100), Ok(vec![]));
    }

    fn stops(run: &mut Run, chat: &str, turn: u64) {
        let chat = chat.to_string();
        assert_eq!(run.apply(Event::Stopping { chat, turn }, 100), Ok(vec![]));
    }

    /// An error, with the run as it was.
    fn refused(run: &mut Run, event: Event) {
        let before = run.clone();
        assert!(!run.apply(event, 100).unwrap_err().is_empty());
        assert_eq!(*run, before);
    }

    fn ignored(run: &mut Run, event: Event) {
        let before = run.clone();
        assert_eq!(ok(run, event), []);
        assert_eq!(*run, before);
    }

    /// One whole turn; what its end leads to.
    fn turn(run: &mut Run, chat: &str, text: &str) -> Vec<Action> {
        assert_eq!(ok(run, started(chat)), []);
        ok(run, end(chat, text))
    }

    /// The step's chat is called after it.
    fn begin(run: &mut Run, step: &str) {
        assert!(run.startable().contains(&step.to_string()));
        let (step, chat) = (step.to_string(), step.to_string());
        assert_eq!(ok(run, Event::Began { step, chat }), []);
    }

    fn approved(version: u32) -> Event {
        Event::Approved {
            version,
            places: vec![place("api")],
            picks: Vec::new(),
        }
    }

    /// As approved before that was a hand-over: what is found is the user's.
    fn approve_alone(run: &mut Run) {
        ok(run, approved(1));
        run.factory = None;
    }

    fn approve_first(run: &mut Run) {
        begin(run, "solution");
        turn(run, "solution", &proposal("One"));
        approve_alone(run);
        begin_told(run, "code");
    }

    /// Begins, and is in its second turn: the first one has read the task.
    fn begin_told(run: &mut Run, step: &str) {
        begin(run, step);
        turn(run, step, QUESTION);
        ok(run, started(step));
    }

    /// In the first turn of the Implementer.
    fn in_first_code() -> Run {
        let mut run = at_approval();
        ok(&mut run, approved(1));
        begin(&mut run, "code");
        ok(&mut run, started("code"));
        run
    }

    fn first_message(run: &Run, id: &str) -> String {
        let step = run.scheme.step(id).unwrap();
        prompts::first_message(run, step, Path::new("/a/K-1.md"))
    }

    fn sent_back() -> Event {
        Event::SentBack {
            comment: "Smaller, please".into(),
        }
    }

    /// The one message to `chat` has all the parts.
    fn says(actions: &[Action], to: &str, parts: &[&str]) {
        let [Send { chat, text, .. }] = actions else {
            panic!("{actions:?}");
        };
        assert_eq!(chat, to);
        for part in parts {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    fn at_approval() -> Run {
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &proposal("One"));
        run
    }

    /// In the second turn of the Implementer.
    fn in_code() -> Run {
        let mut run = new_run();
        approve_first(&mut run);
        run
    }

    fn check_of(run: &Run, step: &str) -> u32 {
        assert!(run.steps[step].live.checking);
        run.steps[step].check
    }

    fn clean(run: &mut Run, step: &str) -> Vec<Action> {
        let check = check_of(run, step);
        let step = step.to_string();
        let commits = run.commits.clone();
        ok(
            run,
            Event::Clean {
                step,
                check,
                commits,
                touched: Vec::new(),
            },
        )
    }

    fn dirty(run: &mut Run, step: &str) -> Vec<Action> {
        let event = Event::Dirty {
            step: step.into(),
            check: check_of(run, step),
            repos: vec!["api".into()],
        };
        ok(run, event)
    }

    fn at_ready() -> Run {
        let mut run = in_code();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        assert!(run.is_ready());
        run
    }

    fn is(run: &Run, step: &str, state: PipeState, why: Option<Why>) {
        let s = &run.steps[step];
        assert_eq!((s.state, &s.why), (state, &why), "{step}");
    }

    fn send(chat: &str, text: String) -> Action {
        Send {
            chat: chat.into(),
            text,
            what: Vec::new(),
        }
    }

    fn go_on(chat: &str) -> Action {
        send(chat, prompts::go_on())
    }

    fn stop(chat: &str) -> Action {
        StopChat { chat: chat.into() }
    }

    fn retry(step: &str) -> Event {
        Event::Retry { step: step.into() }
    }

    fn failed(message: &str) -> Option<Why> {
        Some(Why::Failed {
            message: message.into(),
        })
    }

    #[test]
    fn a_solution_waits_for_the_approval() {
        let mut run = new_run();
        assert_eq!(run.startable(), ["solution"]);
        begin(&mut run, "solution");
        is(&run, "solution", Working, None);
        assert!(run.startable().is_empty());
        let actions = turn(&mut run, "solution", &proposal("One"));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(&run, "solution", Done, None);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(run.solution_version, 1);
        assert!(run.startable().is_empty());
    }

    #[test]
    fn an_answer_without_a_block_needs_the_user() {
        let mut run = new_run();
        begin(&mut run, "solution");
        let actions = turn(&mut run, "solution", QUESTION);
        assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
        is(&run, "solution", NeedsYou, Some(Why::Question));
        // Only an answer goes on, not Continue.
        ignored(&mut run, Event::Continue);
        turn(&mut run, "solution", &proposal("One"));
        is(&run, "solution", Done, None);
    }

    #[test]
    fn a_discussion_keeps_the_solution() {
        let mut run = at_approval();
        let result = run.steps["solution"].result.clone();
        let kept = |run: &Run| {
            is(run, "solution", Done, None);
            is(run, "approval", NeedsYou, Some(Why::Approval));
            assert_eq!(run.steps["solution"].result, result);
            assert_eq!(run.solution_version, 1);
        };
        ok(&mut run, started("solution"));
        kept(&run);
        assert_eq!(ok(&mut run, end("solution", "Because.")), []);
        kept(&run);
        for event in [
            fail("solution", "died", None),
            fail("solution", "auth", None),
            fail("solution", "limit", Some(500)),
            stopped("solution"),
            end("solution", &proposal("One")),
        ] {
            ok(&mut run, started("solution"));
            assert_eq!(ok(&mut run, event), []);
            kept(&run);
        }
        // A broken block goes back, but never closes the approval.
        assert!(matches!(turn(&mut run, "solution", BAD)[..], [Send { .. }]));
        assert!(matches!(turn(&mut run, "solution", BAD)[..], [Send { .. }]));
        kept(&run);

        let actions = turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        assert_eq!(run.solution_version, 2);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        ok(&mut run, approved(2));
        assert_eq!(run.approved.unwrap().text, "Two");
    }

    #[test]
    fn a_bad_block_goes_back_twice() {
        let mut run = new_run();
        begin(&mut run, "solution");
        for _ in 0..2 {
            let actions = turn(&mut run, "solution", BAD);
            let [Send { chat, text, .. }] = &actions[..] else {
                panic!("{actions:?}");
            };
            assert_eq!(chat, "solution");
            assert!(text.contains("could not be taken"), "{text}");
            is(&run, "solution", Working, None);
        }
        let actions = turn(&mut run, "solution", BAD);
        assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
        is(&run, "solution", NeedsYou, Some(Why::NoBlock));
        // The user wrote: the count starts again.
        let actions = turn(&mut run, "solution", BAD);
        assert!(matches!(actions[..], [Send { .. }]));
    }

    #[test]
    fn sending_back_continues_the_architect() {
        let mut run = at_approval();
        refused(
            &mut run,
            Event::SentBack {
                comment: " \n".into(),
            },
        );
        let comment = || Event::SentBack {
            comment: "Smaller, please".into(),
        };
        let actions = ok(&mut run, comment());
        assert_eq!(
            actions,
            [send(
                "solution",
                prompts::sent_back("Smaller, please", false)
            )]
        );
        assert!(prompts::sent_back("Smaller, please", false).contains("Smaller, please"));
        is(&run, "solution", Working, None);
        is(&run, "approval", Waiting, None);
        refused(&mut run, comment());
        refused(&mut run, approved(1));
        let actions = turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        assert_eq!(run.solution_version, 2);
    }

    #[test]
    fn an_old_version_is_not_approved() {
        let mut run = at_approval();
        turn(&mut run, "solution", &proposal("Two"));
        refused(&mut run, approved(1));
        ok(&mut run, approved(2));
        // A second click.
        refused(&mut run, approved(2));
    }

    #[test]
    fn approving_starts_the_code() {
        let mut run = at_approval();
        assert_eq!(ok(&mut run, approved(1)), []);
        assert_eq!(run.startable(), ["code"]);
        assert_eq!(run.places, [place("api")]);
        assert_eq!(run.approved.as_ref().unwrap().text, "One");
        is(&run, "approval", Done, None);
    }

    #[test]
    fn code_is_done_only_when_clean() {
        let mut run = in_code();
        let ask = |check| CheckClean {
            step: "code".into(),
            check,
        };
        assert_eq!(ok(&mut run, end("code", CODE)), [ask(1)]);
        is(&run, "code", Working, None);
        for check in 2..4 {
            let actions = dirty(&mut run, "code");
            assert_eq!(
                actions,
                [send("code", prompts::uncommitted(&["api".into()]))]
            );
            assert_eq!(turn(&mut run, "code", CODE), [ask(check)]);
        }
        assert_eq!(dirty(&mut run, "code"), [notify(News::NeedsYou, "code")]);
        is(
            &run,
            "code",
            NeedsYou,
            failed("There are uncommitted changes in: api"),
        );
        // The user stepped in: the rounds start again.
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
        turn(&mut run, "code", CODE);
        assert!(matches!(dirty(&mut run, "code")[..], [Send { .. }]));
        turn(&mut run, "code", CODE);
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        is(&run, "code", Done, None);
        is(&run, "ready", Done, None);
        assert!(run.is_ready() && !run.seen);
    }

    #[test]
    fn an_answer_to_an_older_check_is_not_taken() {
        let mut run = in_code();
        let clean_as = |check| Event::Clean {
            step: "code".into(),
            check,
            commits: Commits::new(),
            touched: Vec::new(),
        };
        ignored(&mut run, clean_as(0));
        ok(&mut run, end("code", CODE));
        // A turn began before the answer came, and ended before it was read.
        ok(&mut run, started("code"));
        ignored(&mut run, clean_as(1));
        ok(&mut run, end("code", CODE));
        ignored(&mut run, clean_as(1));
        ignored(
            &mut run,
            Event::Dirty {
                step: "code".into(),
                check: 1,
                repos: vec!["api".into()],
            },
        );
        let unread = |check| Event::CheckFailed {
            step: "code".into(),
            check,
            message: "no repository".into(),
        };
        ignored(&mut run, unread(1));
        assert_eq!(ok(&mut run, unread(2)), [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed("no repository"));

        let mut run = in_code();
        ok(&mut run, end("code", CODE));
        ok(&mut run, Event::Stop);
        ignored(&mut run, clean_as(1));
    }

    #[test]
    fn one_more_repository() {
        let mut run = in_code();
        let actions = ok(&mut run, end("code", NEEDS));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        let web = WantedRepo {
            name: "web".into(),
            why: "the form".into(),
        };
        is(
            &run,
            "code",
            NeedsYou,
            Some(Why::Repos { repos: vec![web] }),
        );
        refused(&mut run, retry("code"));
        let mut other = run.clone();

        let added = || Event::ReposAdded {
            step: "code".into(),
            places: vec![place("web")],
        };
        // Those of an earlier request, say.
        let step = "code".to_string();
        let places = vec![place("docs")];
        refused(&mut run, Event::ReposAdded { step, places });
        let told = prompts::repos_added(&[place("web")]);
        assert_eq!(ok(&mut run, added()), [send("code", told)]);
        assert_eq!(run.places, [place("api"), place("web")]);
        is(&run, "code", Working, None);
        refused(&mut run, added());

        let no = || Event::ReposRefused {
            step: "code".into(),
            comment: "Not now".into(),
        };
        let told = prompts::repos_refused("Not now");
        assert_eq!(ok(&mut other, no()), [send("code", told)]);
        assert_eq!(other.places, [place("api")]);
        refused(&mut other, no());
    }

    #[test]
    fn a_later_solution_is_only_offered() {
        let mut run = in_code();
        let actions = turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
        assert_eq!(run.offered.as_ref().unwrap().text, "Two");
        assert_eq!(run.approved.as_ref().unwrap().text, "One");
        is(&run, "code", Working, None);
        is(&run, "approval", Done, None);
        // Nor does it hold up the end.
        ok(&mut run, end("code", CODE));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        refused(&mut run, approved(1));

        let mut dropped = run.clone();
        let before = run.clone();
        assert_eq!(ok(&mut dropped, Event::OfferDropped), []);
        assert_eq!(dropped.offered, None);
        dropped.offered = before.offered.clone();
        assert_eq!(dropped, before);

        // `api` keeps the commit it started from.
        let mut api = place("api");
        api.start = "later".into();
        let event = Event::Approved {
            version: 2,
            places: vec![api, place("web")],
            picks: Vec::new(),
        };
        let actions = ok(&mut run, event);
        let places = [place("api"), place("web")];
        let two = run.approved.clone().unwrap();
        assert_eq!(two.text, "Two");
        assert_eq!(
            actions,
            [send("code", prompts::new_solution(&two, &[], &places))]
        );
        assert_eq!(run.places, places);
        assert_eq!(run.offered, None);
        is(&run, "code", Working, None);
        is(&run, "ready", Waiting, None);
        assert_eq!(run.steps["code"].result, None);
        refused(&mut run, Event::OfferDropped);
        refused(&mut run, approved(2));
        // It has to report on the new one.
        turn(&mut run, "code", QUESTION);
        is(&run, "code", NeedsYou, Some(Why::Question));
    }

    #[test]
    fn going_back_to_the_approved_solution_withdraws_the_offer() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(turn(&mut run, "solution", &proposal("One")), []);
        assert_eq!(run.offered, None);
    }

    #[test]
    fn a_new_solution_before_the_code_began_is_in_its_first_message() {
        let mut run = at_approval();
        ok(&mut run, approved(1));
        turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(ok(&mut run, approved(2)), []);
        assert_eq!(run.startable(), ["code"]);
    }

    #[test]
    fn a_new_solution_goes_to_one_edit_step_after_another() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin_told(&mut run, "code2");
        turn(&mut run, "solution", &proposal("Two"));
        let actions = ok(&mut run, approved(2));
        let told = |chat, run: &Run| {
            let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places);
            send(chat, text)
        };
        assert_eq!(actions, [stop("code2"), told("code", &run)]);
        is(&run, "code", Working, None);
        is(&run, "code2", Waiting, None);
        assert_eq!(ok(&mut run, stopped("code2")), []);
        is(&run, "code2", Waiting, None);
        turn(&mut run, "code", CODE);
        // Told in its own chat, not started like a new step.
        assert_eq!(clean(&mut run, "code"), [told("code2", &run)]);
        is(&run, "code2", Working, None);
        assert!(run.startable().is_empty());
        turn(&mut run, "code2", CODE);
        assert_eq!(clean(&mut run, "code2"), [notify(News::Ready, "ready")]);
    }

    #[test]
    fn a_stopped_edit_step_is_told_only_after_its_end() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin_told(&mut run, "code2");
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, approved(2));
        turn(&mut run, "code", CODE);
        assert_eq!(clean(&mut run, "code"), []);
        assert!(run.startable().is_empty());
        assert!(matches!(ok(&mut run, stopped("code2"))[..], [Send { .. }]));
    }

    #[test]
    fn continue_goes_on_with_one_edit_step_after_another() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin_told(&mut run, "code2");
        // The user wrote to the first one, and then stopped both.
        ok(&mut run, started("code"));
        assert_eq!(ok(&mut run, Event::Stop), [stop("code"), stop("code2")]);
        ok(&mut run, stopped("code"));
        ok(&mut run, stopped("code2"));
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
        is(&run, "code2", Waiting, None);
        turn(&mut run, "code", "Renamed.");
        let mut paused = run.clone();
        assert_eq!(clean(&mut run, "code"), [go_on("code2")]);
        // The user was faster: nothing is left to say.
        ok(&mut paused, Event::Pause);
        assert_eq!(clean(&mut paused, "code"), []);
        assert_eq!(ok(&mut paused, started("code2")), []);
        is(&paused, "code2", Working, None);
    }

    #[test]
    fn a_new_solution_reaches_a_step_that_stands() {
        let offer = |run: &mut Run| {
            turn(run, "solution", &proposal("Two"));
        };
        let told = |run: &Run| {
            let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places);
            send("code", text)
        };
        // A limit still has to pass.
        let mut run = in_code();
        ok(&mut run, fail("code", "limit", Some(500)));
        offer(&mut run);
        assert_eq!(ok(&mut run, approved(2)), []);
        is(
            &run,
            "code",
            Interrupted,
            Some(Why::Limit {
                until: 500,
                of: None,
            }),
        );
        // Unless the user writes first: then it joins that turn.
        let mut wrote = run.clone();
        assert_eq!(ok(&mut wrote, started("code")), [told(&run)]);
        is(&wrote, "code", Working, None);
        says(&run.apply(Event::Tick, 500).unwrap(), "code", &["Two"]);

        // The stopped turn has yet to end.
        let mut run = in_code();
        offer(&mut run);
        ok(&mut run, Event::Stop);
        ok(&mut run, Event::Continue);
        assert_eq!(ok(&mut run, approved(2)), []);
        assert_eq!(ok(&mut run, stopped("code")), [told(&run)]);
    }

    #[test]
    fn a_new_solution_waits_for_continue() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, Event::Stop);
        ok(&mut run, stopped("code"));
        assert_eq!(ok(&mut run, approved(2)), []);
        let actions = ok(&mut run, Event::Continue);
        let text = prompts::new_solution(run.approved.as_ref().unwrap(), &[], &run.places);
        assert_eq!(actions, [send("code", text)]);
    }

    #[test]
    fn a_failure_is_tried_once_more() {
        for code in ["died", "error"] {
            let mut run = in_code();
            assert_eq!(ok(&mut run, fail("code", code, None)), [go_on("code")]);
            is(&run, "code", Working, None);
            ok(&mut run, started("code"));
            let actions = ok(&mut run, fail("code", code, None));
            assert_eq!(actions, [notify(News::NeedsYou, "code")]);
            is(&run, "code", NeedsYou, failed(&format!("it {code}")));
        }
        for code in ["auth", "not_found", "folder"] {
            let mut run = in_code();
            let actions = ok(&mut run, fail("code", code, None));
            assert_eq!(actions, [notify(News::NeedsYou, "code")]);
            is(&run, "code", NeedsYou, failed(&format!("it {code}")));
            assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
        }
        // Also in a step that was done.
        let mut run = at_ready();
        ok(&mut run, started("code"));
        let actions = ok(&mut run, fail("code", "died", None));
        assert_eq!(actions, [go_on("code")]);
        ok(&mut run, started("code"));
        ok(&mut run, fail("code", "died", None));
        is(&run, "code", NeedsYou, failed("it died"));
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
    }

    #[test]
    fn a_first_message_that_did_not_get_there_is_sent_again() {
        let mut run = new_run();
        begin(&mut run, "solution");
        assert_eq!(ok(&mut run, fail("solution", "died", None)), []);
        assert_eq!(run.startable(), ["solution"]);
        begin(&mut run, "solution");
        let actions = ok(&mut run, fail("solution", "died", None));
        assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
    }

    #[test]
    fn a_limit_waits_for_its_reset() {
        let limit = |until| Some(Why::Limit { until, of: None });
        let mut run = in_code();
        assert_eq!(ok(&mut run, fail("code", "limit", Some(500))), []);
        is(&run, "code", Interrupted, limit(500));
        assert_eq!(run.apply(Event::Tick, 499), Ok(vec![]));
        assert_eq!(run.apply(Event::Tick, 500), Ok(vec![go_on("code")]));
        is(&run, "code", Working, None);
        // Not a retry.
        ok(&mut run, started("code"));
        let actions = ok(&mut run, fail("code", "died", None));
        assert_eq!(actions, [go_on("code")]);
        for resets_at in [None, Some(99)] {
            ok(&mut run, started("code"));
            ok(&mut run, fail("code", "limit", resets_at));
            is(&run, "code", Interrupted, limit(1900));
            ok(&mut run, Event::Continue);
        }
        // While paused only Continue goes on.
        ok(&mut run, started("code"));
        ok(&mut run, fail("code", "limit", Some(500)));
        ok(&mut run, Event::Pause);
        assert_eq!(run.apply(Event::Tick, 600), Ok(vec![]));
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
    }

    #[test]
    fn only_a_limit_that_names_a_model_leaves_the_others() {
        let met = |of: Option<&str>| {
            let mut run = in_code();
            let Event::TurnEnded(mut end) = fail("code", "limit", Some(500)) else {
                unreachable!()
            };
            end.error.as_mut().unwrap().limit = of.map(String::from);
            ok(&mut run, Event::TurnEnded(end));
            // Kept with the run.
            let json = serde_json::to_string(&run).unwrap();
            let run: Run = serde_json::from_str(&json).unwrap();
            assert_eq!(run.steps["code"].state, Interrupted);
            run.steps["code"].why.clone().unwrap()
        };
        for of in ["seven_day_opus", "seven_day_sonnet"] {
            assert!(!met(Some(of)).holds_everyone(499), "{of}");
        }
        for of in [
            None,
            Some("five_hour"),
            Some("seven_day"),
            Some("seven_day_overage_included"),
            Some("overage"),
            Some("one_of_tomorrow"),
        ] {
            assert!(met(of).holds_everyone(499), "{of:?}");
            assert!(!met(of).holds_everyone(500), "{of:?}");
        }
        assert!(!Why::Stopped.holds_everyone(0));
        // From before the kind was kept.
        let old: Why = serde_json::from_str(r#"{"kind":"limit","until":500}"#).unwrap();
        assert!(old.holds_everyone(499));
    }

    #[test]
    fn a_stop_by_the_user_waits() {
        let mut run = in_code();
        assert_eq!(ok(&mut run, stopped("code")), []);
        is(&run, "code", NeedsYou, Some(Why::Stopped));
        ok(&mut run, started("code"));
        is(&run, "code", Working, None);
    }

    #[test]
    fn pause_lets_work_end() {
        let mut run = new_run();
        ok(&mut run, Event::Pause);
        assert!(run.startable().is_empty());
        ok(&mut run, Event::Continue);
        begin(&mut run, "solution");
        ok(&mut run, Event::Pause);
        let actions = turn(&mut run, "solution", &proposal("One"));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        // The approval is a hand-over, which goes on.
        ok(&mut run, approved(1));
        assert_eq!(run.startable(), ["code"]);
        ok(&mut run, Event::Pause);
        assert!(run.startable().is_empty());
        assert_eq!(ok(&mut run, Event::Continue), []);
        assert_eq!(run.startable(), ["code"]);
    }

    #[test]
    fn stop_interrupts() {
        let mut run = in_code();
        assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
        assert!(run.paused);
        is(&run, "code", Interrupted, Some(Why::Stopped));
        // Whatever the end says: it may have been on its way already.
        let mut late = run.clone();
        assert_eq!(ok(&mut run, stopped("code")), []);
        assert_eq!(ok(&mut late, end("code", CODE)), []);
        for run in [&mut run, &mut late] {
            is(run, "code", Interrupted, Some(Why::Stopped));
            assert_eq!(ok(run, Event::Continue), [go_on("code")]);
            assert!(!run.paused);
            is(run, "code", Working, None);
        }
    }

    #[test]
    fn continue_waits_for_the_stopped_turn_to_end() {
        let mut run = in_code();
        ok(&mut run, Event::Stop);
        // A message sent now would be given back unread.
        assert_eq!(ok(&mut run, Event::Continue), []);
        is(&run, "code", Working, None);
        assert_eq!(ok(&mut run, stopped("code")), [go_on("code")]);
        is(&run, "code", Working, None);
        ok(&mut run, started("code"));
        ok(&mut run, stopped("code"));
        is(&run, "code", NeedsYou, Some(Why::Stopped));

        // Stopped before its turn was reported.
        let mut run = new_run();
        begin(&mut run, "solution");
        ok(&mut run, Event::Stop);
        ok(&mut run, started("solution"));
        is(&run, "solution", Interrupted, Some(Why::Stopped));
        ok(&mut run, stopped("solution"));
        is(&run, "solution", Interrupted, Some(Why::Stopped));
        // The user may go on in the chat itself.
        ok(&mut run, started("solution"));
        is(&run, "solution", Working, None);
    }

    #[test]
    fn a_restart_keeps_what_is_done() {
        let mut run = new_run();
        begin_told(&mut run, "solution");
        let mut paused = run.clone();
        assert_eq!(ok(&mut run, Event::Restarted), [go_on("solution")]);
        is(&run, "solution", Working, None);
        ok(&mut paused, Event::Pause);
        assert_eq!(ok(&mut paused, Event::Restarted), []);
        is(&paused, "solution", Interrupted, Some(Why::Restarted));

        let mut run = in_code();
        assert_eq!(ok(&mut run, Event::Restarted), []);
        is(&run, "solution", Done, None);
        is(&run, "approval", Done, None);
        is(&run, "code", Interrupted, Some(Why::Restarted));
        assert_eq!(ok(&mut run, Event::Tick), []);
        assert!(run.startable().is_empty());
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
    }

    #[test]
    fn a_message_after_the_end_reopens_the_code() {
        let mut run = at_ready();
        run.seen = true;
        assert_eq!(ok(&mut run, started("code")), []);
        is(&run, "code", Working, None);
        is(&run, "ready", Waiting, None);
        let actions = ok(&mut run, end("code", "Renamed."));
        assert!(matches!(actions[..], [CheckClean { .. }]));
        assert!(run.steps["code"].result.is_some());
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        assert!(run.is_ready() && !run.seen);
        // Asking for a repository is more than a remark: it has to report.
        turn(&mut run, "code", NEEDS);
        ok(
            &mut run,
            Event::ReposRefused {
                step: "code".into(),
                comment: String::new(),
            },
        );
        turn(&mut run, "code", QUESTION);
        is(&run, "code", NeedsYou, Some(Why::Question));
    }

    /// The end of turns a waiting message has joined.
    fn joined(chat: &str, texts: &[&str]) -> Event {
        Event::TurnEnded(TurnEnd {
            answers: texts.iter().map(|text| said(text)).collect(),
            tokens: 10,
            ..TurnEnd::of(chat)
        })
    }

    #[test]
    fn a_result_before_a_waiting_message_is_not_lost() {
        let mut run = in_code();
        let actions = ok(&mut run, joined("code", &[CODE, "You are welcome."]));
        assert!(matches!(actions[..], [CheckClean { .. }]));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

        // The last one counts, whatever is in those before it.
        let mut run = new_run();
        begin(&mut run, "solution");
        ok(&mut run, started("solution"));
        let texts = [BAD, &proposal("One"), &proposal("Two"), "Fine."];
        ok(&mut run, joined("solution", &texts));
        assert_eq!(run.to_approve(1).unwrap().text, "Two");
        // Also in a discussion.
        ok(&mut run, started("solution"));
        ok(&mut run, joined("solution", &[&proposal("Three"), "Fine."]));
        assert_eq!(run.to_approve(2).unwrap().text, "Three");

        // None at all is a question, as before.
        let mut run = in_code();
        ok(&mut run, joined("code", &["Hm.", QUESTION]));
        is(&run, "code", NeedsYou, Some(Why::Question));
    }

    /// Its turn has ended with this text, and the process died before it read the
    /// message that waited.
    fn died_after(chat: &str, text: &str) -> Event {
        let Event::TurnEnded(end) = fail(chat, "died", None) else {
            unreachable!()
        };
        Event::TurnEnded(TurnEnd {
            answers: vec![said(text)],
            tokens: 7,
            ..end
        })
    }

    #[test]
    fn a_message_lost_between_two_turns_is_told_again() {
        let mut run = in_code();
        ok(&mut run, started("code"));
        turn(&mut run, "solution", &proposal("Two"));
        says(&ok(&mut run, approved(2)), "code", &["Two"]);
        // The code of the old solution does not make the step ready.
        let actions = ok(&mut run, died_after("code", CODE));
        says(&actions, "code", &["Two", TOLD_BEFORE]);
        is(&run, "code", Working, None);
        assert_eq!(run.steps["code"].result, None);
        // The agent answers again.
        let actions = turn(&mut run, "code", CODE);
        assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
        clean(&mut run, "code");
        assert!(run.is_ready());

        // The same with a new analysis.
        let mut run = new_run();
        begin(&mut run, "solution");
        ok(&mut run, started("solution"));
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        let actions = ok(&mut run, died_after("solution", &proposal("Old")));
        says(&actions, "solution", &["analysed again"]);
        assert_eq!(run.proposed(), None);
        turn(&mut run, "solution", &proposal("New"));
        assert_eq!(run.proposed().unwrap().text, "New");
    }

    #[test]
    fn a_solution_said_before_a_lost_remark_counts() {
        // Nothing is sent again to a step that is done.
        let mut run = at_approval();
        ok(&mut run, started("solution"));
        ok(&mut run, died_after("solution", &proposal("Two")));
        assert_eq!(run.proposed().unwrap().text, "Two");
        is(&run, "solution", Done, None);
        // Neither is a block that cannot be read, nor what was stopped.
        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, died_after("solution", BAD)), []);
        let Event::TurnEnded(end) = died_after("solution", &proposal("Three")) else {
            unreachable!()
        };
        ok(&mut run, started("solution"));
        let end = TurnEnd {
            error: None,
            stopped: true,
            ..end
        };
        ok(&mut run, Event::TurnEnded(end));
        assert_eq!(run.proposed().unwrap().text, "Two");
    }

    #[test]
    fn a_result_from_before_what_jirmux_told_is_outdated() {
        // Written for the solution that another one has replaced since.
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        says(&ok(&mut run, approved(2)), "code", &["Two"]);
        let mut answered = run.clone();
        ok(&mut run, joined("code", &[CODE, QUESTION]));
        is(&run, "code", NeedsYou, Some(Why::Question));
        assert_eq!(run.steps["code"].result, None);
        // What came after it is not.
        ok(&mut answered, joined("code", &[QUESTION, CODE]));
        assert_eq!(clean(&mut answered, "code"), [notify(News::Ready, "ready")]);
        // The next turns are not marked by it.
        turn(&mut run, "code", QUESTION);
        ok(&mut run, started("code"));
        ok(&mut run, joined("code", &[CODE, "Fine."]));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

        // From an analysis that was made again.
        let mut run = new_run();
        begin_told(&mut run, "solution");
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        ok(&mut run, joined("solution", &[&proposal("One"), QUESTION]));
        is(&run, "solution", NeedsYou, Some(Why::Question));
        assert_eq!(run.solution_version, 0);
    }

    #[test]
    fn a_remark_beside_a_running_server_ends_with_the_check() {
        let mut run = in_code();
        ok(&mut run, waits("code", CODE));
        clean(&mut run, "code");
        ok(&mut run, started("code"));
        let actions = ok(&mut run, waits("code", "Renamed."));
        assert!(matches!(actions[..], [CheckClean { .. }]));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        assert!(run.is_ready());
    }

    #[test]
    fn a_denial_leaves_background_work_to_stop() {
        let mut run = in_code();
        let Event::TurnEnded(denied) = stopped("code") else {
            unreachable!()
        };
        let denied = TurnEnd {
            background: true,
            ..denied
        };
        ok(&mut run, Event::TurnEnded(denied));
        is(&run, "code", NeedsYou, Some(Why::Stopped));
        assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
    }

    #[test]
    fn a_new_analysis() {
        let redone = |at| Event::AnalysisRedone { at };
        let told = || send("solution", prompts::analysis_redone(false));
        let mut run = new_run();
        assert_eq!(ok(&mut run, redone(6)), []);
        assert_eq!(run.analysis_at, 6);

        let mut run = at_approval();
        ignored(&mut run, redone(5));
        assert_eq!(ok(&mut run, redone(50)), [told()]);
        assert_eq!((run.analysis_at, run.task_changed), (50, false));
        is(&run, "solution", Working, None);
        is(&run, "approval", Waiting, None);

        // While paused it waits.
        let mut run = at_approval();
        ok(&mut run, Event::Pause);
        assert_eq!(ok(&mut run, redone(50)), []);
        is(&run, "approval", Waiting, None);
        assert_eq!(ok(&mut run, Event::Continue), [told()]);

        // The stopped turn has yet to end.
        let mut run = new_run();
        begin_told(&mut run, "solution");
        ok(&mut run, Event::Stop);
        ok(&mut run, Event::Continue);
        assert_eq!(ok(&mut run, redone(50)), []);
        assert_eq!(ok(&mut run, stopped("solution")), [told()]);

        let mut run = in_code();
        assert_eq!(ok(&mut run, redone(50)), []);
        assert!(run.task_changed);
        assert_eq!(run.analysis_at, 50);
        ignored(&mut run, redone(50));
    }

    #[test]
    fn a_solution_of_the_new_analysis_ends_the_warning() {
        let at = |run: &mut Run, now, event| run.apply(event, now).unwrap();
        let offer = |run: &mut Run, (began, over), text: &str| {
            at(run, began, started("solution"));
            at(run, over, end("solution", &proposal(text)));
        };
        let mut run = in_code();
        at(&mut run, 200, started("solution"));
        ok(&mut run, Event::AnalysisRedone { at: 210 });
        // Begun before the analysis was there.
        at(&mut run, 220, end("solution", &proposal("Two")));
        ok(&mut run, approved(2));
        assert!(run.task_changed);
        // Kept, it changes nothing.
        offer(&mut run, (230, 240), "Three");
        ok(&mut run, Event::OfferDropped);
        assert!(run.task_changed);
        offer(&mut run, (250, 260), "Three");
        ok(&mut run, approved(4));
        assert!(!run.task_changed);
        // Proposed before, and again after the next analysis.
        offer(&mut run, (270, 280), "Four");
        ok(&mut run, Event::AnalysisRedone { at: 300 });
        assert!(run.task_changed);
        offer(&mut run, (310, 320), "Four");
        ok(&mut run, approved(5));
        assert!(!run.task_changed);
    }

    #[test]
    fn a_deleted_chat() {
        let gone = |chat: &str| Event::ChatGone { chat: chat.into() };
        let mut run = in_code();
        ignored(&mut run, gone("solution"));
        assert_eq!(ok(&mut run, gone("code")), []);
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
        assert!(run.startable().is_empty());
        assert_eq!(ok(&mut run, retry("code")), []);
        assert_eq!(run.steps["code"].chat, None);
        assert_eq!(run.startable(), ["code"]);
    }

    #[test]
    fn a_chat_jirmux_misses_is_told_to_the_user() {
        let missing = |chat: &str| Event::ChatMissing { chat: chat.into() };
        let mut run = in_code();
        ok(&mut run, started("code"));
        let actions = ok(&mut run, missing("code"));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
        assert_eq!(run.steps["code"].live.turn_since, None);
        // Told once, and not at all to who has deleted it.
        assert_eq!(ok(&mut run, missing("code")), []);
        let mut run = in_code();
        ok(
            &mut run,
            Event::ChatGone {
                chat: "code".into(),
            },
        );
        assert_eq!(ok(&mut run, missing("code")), []);
        // A step that is done needs no chat.
        ignored(&mut in_code(), missing("solution"));
    }

    #[test]
    fn a_chat_without_its_record_is_replaced_once_deleted() {
        let mut run = in_code();
        // Not tried again by itself: it would fail the same way.
        let actions = ok(&mut run, fail("code", "no_agent", None));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed("it no_agent"));
        ok(
            &mut run,
            Event::ChatGone {
                chat: "code".into(),
            },
        );
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
        ok(&mut run, retry("code"));
        assert_eq!(run.startable(), ["code"]);
        assert_eq!(run.steps["code"].chat, None);
    }

    #[test]
    fn a_text_from_before_the_approval_is_not_sent_to_an_edit_agent() {
        // research -> solution -> approval -> code -> notes -> last.
        let text = |id, after: &[&str]| agent_step(id, after, "architect", ResultKind::Text);
        let mut scheme = Scheme::plain();
        for step in &mut scheme.steps {
            match step.id.as_str() {
                "solution" => step.after = vec!["research".into()],
                "ready" => step.after = vec!["last".into()],
                _ => {}
            }
        }
        scheme.steps.extend([
            text("research", &["analysis"]),
            text("notes", &["code"]),
            agent_step("last", &["notes"], "implementer", ResultKind::Code),
        ]);
        let mut run = run_of(scheme);
        let said = |text: &str| {
            let text = text.into();
            Some(StepResult::Text { text })
        };
        run.steps.get_mut("research").unwrap().result = said("Found before");
        run.steps.get_mut("notes").unwrap().result = said("Found after");
        // The Architect reads it, and so does any agent that cannot write.
        assert!(first_message(&run, "solution").contains("Found before"));
        assert!(first_message(&run, "notes").contains("Found before"));
        assert!(!first_message(&run, "code").contains("Found before"));
        let last = first_message(&run, "last");
        assert!(last.contains("Found after") && !last.contains("Found before"));
    }

    #[test]
    fn time_and_tokens_add_up() {
        let mut run = new_run();
        begin(&mut run, "solution");
        for (event, now) in [
            (started("solution"), 100),
            // Only the first one sets the clock.
            (started("solution"), 110),
            (end("solution", QUESTION), 130),
            (started("solution"), 500),
            (end("solution", &proposal("One")), 505),
        ] {
            run.apply(event, now).unwrap();
        }
        let s = &run.steps["solution"];
        assert_eq!((s.worked, s.tokens), (35, 20));
        assert_eq!((s.started_at, s.finished_at), (Some(100), Some(505)));
    }

    #[test]
    fn serde_round_trip() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, end("code", NEEDS));
        let json = serde_json::to_string(&run).unwrap();
        assert!(!json.contains("live"));
        assert_eq!(
            serde_json::from_str::<Run>(&json).unwrap(),
            run.clone().at_rest()
        );

        // A file from before a hidden field was there.
        let mut old = serde_json::to_value(&run).unwrap();
        let step = old["steps"]["code"].as_object_mut().unwrap();
        for hidden in [
            "ran",
            "checked",
            "accepted",
            "bad_blocks",
            "dirty",
            "retried",
            "said",
            "check",
            "reopened",
            "owed",
        ] {
            assert!(step.remove(hidden).is_some(), "{hidden}");
        }
        // Those of 0.9.0.
        for gone in ["sent", "told", "cut", "overtaken", "silent", "background"] {
            step.insert(gone.into(), true.into());
        }
        assert!(old.as_object_mut().unwrap().remove("commits").is_some());
        for agent in old["agents"].as_array_mut().unwrap() {
            let agent = agent.as_object_mut().unwrap();
            assert!(agent.remove("commands").is_some());
        }
        serde_json::from_value::<Run>(old).unwrap();
    }

    #[test]
    fn the_implementer_gets_the_solution_and_its_worktrees() {
        let run = new_run();
        let text = first_message(&run, "solution");
        for part in ["K-1: Add a field", "Propose a solution.", "/a/K-1.md"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("Work in:"), "{text}");

        // What was proposed later and not approved is not passed on.
        let mut run = two_codes();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        let text = first_message(&run, "code");
        for part in ["Implement the approved", "One", "- api: /w/K-1/api"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("Two") && !text.contains("- api: All"));
        assert!(first_message(&run, "code2").contains("- api: All"));
    }

    #[test]
    fn silence_is_told_once_a_turn() {
        let silent = || Event::Silent {
            step: "code".into(),
        };
        let mut run = in_code();
        assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
        assert!(run.steps["code"].live.silent);
        ignored(&mut run, silent());
        ok(&mut run, end("code", QUESTION));
        assert!(!run.steps["code"].live.silent);
        ignored(&mut run, silent());
    }

    #[test]
    fn what_nobody_asked_is_refused() {
        let mut run = in_code();
        let step = || "code".to_string();
        refused(&mut run, approved(1));
        refused(&mut run, retry("code"));
        refused(&mut run, retry("solution"));
        refused(&mut run, retry("ghost"));
        refused(&mut run, Event::OfferDropped);
        let places = vec![place("web")];
        refused(
            &mut run,
            Event::ReposAdded {
                step: step(),
                places,
            },
        );
        refused(
            &mut run,
            Event::Began {
                step: step(),
                chat: "other".into(),
            },
        );
        ignored(
            &mut run,
            Event::StartFailed {
                step: step(),
                message: "late".into(),
            },
        );
        let mut run = at_approval();
        refused(&mut run, retry("approval"));
        // Chats of nobody here.
        for event in [
            started("ghost"),
            end("ghost", CODE),
            Event::ChatGone {
                chat: "ghost".into(),
            },
        ] {
            ignored(&mut run, event);
        }
    }

    #[test]
    fn a_failed_start_can_be_tried_again() {
        let mut run = new_run();
        let event = Event::StartFailed {
            step: "solution".into(),
            message: "no claude".into(),
        };
        assert_eq!(ok(&mut run, event), [notify(News::NeedsYou, "solution")]);
        is(&run, "solution", NeedsYou, failed("no claude"));
        ok(&mut run, retry("solution"));
        assert_eq!(run.startable(), ["solution"]);
    }

    #[test]
    fn a_step_starts_when_all_before_it_are_done() {
        let read = |id, after: &[&str]| agent_step(id, after, "architect", ResultKind::Text);
        let steps = vec![
            read("risks", &["approval"]),
            read("review", &["code", "risks"]),
        ];
        let mut run = with(steps, &["review"]);
        begin(&mut run, "solution");
        turn(&mut run, "solution", &proposal("One"));
        ok(&mut run, approved(1));
        // Side by side.
        assert_eq!(run.startable(), ["code", "risks"]);
        begin(&mut run, "code");
        begin(&mut run, "risks");
        turn(&mut run, "code", CODE);
        clean(&mut run, "code");
        assert!(run.startable().is_empty());
        assert_eq!(turn(&mut run, "risks", TEXT), []);
        assert_eq!(run.startable(), ["review"]);
        // The code works again: what it leads to waits.
        ok(&mut run, started("code"));
        assert!(run.startable().is_empty());
    }

    #[test]
    fn ready_waits_for_a_step_far_before_it() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin(&mut run, "code2");
        turn(&mut run, "code2", CODE);
        clean(&mut run, "code2");
        assert!(run.is_ready());
        ok(&mut run, started("code"));
        assert!(!run.is_ready());
        ok(&mut run, end("code", "Done."));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    }

    #[test]
    fn a_discussion_does_not_send_a_bad_block_back_for_ever() {
        let mut run = at_approval();
        // Every answer to what jirmux sends is as bad.
        let sends = (0..20).take_while(|_| !turn(&mut run, "solution", BAD).is_empty());
        assert_eq!(sends.count(), 2);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        // The turn after the last one was the user's: it may go back again.
        let mut run = at_approval();
        for left in [1, 1, 0, 1] {
            assert_eq!(turn(&mut run, "solution", BAD).len(), left);
        }
    }

    #[test]
    fn a_stop_also_ends_a_discussion() {
        let mut run = at_approval();
        assert_eq!(ok(&mut run.clone(), Event::Stop), []);
        // Just sent by jirmux.
        let mut sent = run.clone();
        turn(&mut sent, "solution", BAD);
        assert_eq!(ok(&mut sent, Event::Stop), [stop("solution")]);

        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, Event::Stop), [stop("solution")]);
        is(&run, "solution", Done, None);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        // The user's comment waits for the end.
        assert_eq!(ok(&mut run, sent_back()), []);
        let actions = ok(&mut run, stopped("solution"));
        says(&actions, "solution", &["Smaller, please"]);
    }

    /// `Two` is approved while the code works on `One`.
    fn told_two(mut run: Run) -> Run {
        turn(&mut run, "solution", &proposal("Two"));
        says(&ok(&mut run, approved(2)), "code", &["Two"]);
        run
    }

    #[test]
    fn a_new_solution_is_told_until_a_turn_has_read_it() {
        let mut run = told_two(in_code());
        ok(&mut run, Event::Stop);
        ok(&mut run, stopped("code"));
        // It may have read it, and begun.
        let parts = ["Two", "go on from where you stopped"];
        says(&ok(&mut run, Event::Continue), "code", &parts);

        let mut run = told_two(in_code());
        ok(&mut run, Event::Restarted);
        // Also from the file.
        let json = serde_json::to_string(&run).unwrap();
        let mut run: Run = serde_json::from_str(&json).unwrap();
        says(&ok(&mut run, Event::Continue), "code", &["Two"]);

        // What was wrong with a block about the old one is of no interest.
        let mut run = in_code();
        ok(&mut run, end("code", BAD));
        ok(&mut run, stopped("code"));
        turn(&mut run, "solution", &proposal("Two"));
        let actions = ok(&mut run, approved(2));
        says(&actions, "code", &["Two"]);
        assert!(!format!("{actions:?}").contains("could not be taken"));

        let mut run = told_two(in_code());
        ok(&mut run, fail("code", "limit", Some(500)));
        says(&run.apply(Event::Tick, 500).unwrap(), "code", &["Two"]);

        let mut run = told_two(at_ready());
        ok(&mut run, started("code"));
        ok(&mut run, fail("code", "not_found", None));
        says(&ok(&mut run, retry("code")), "code", &["Two"]);
        // Read at last: from here on it only goes on.
        turn(&mut run, "code", QUESTION);
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);

        // The first turn had not ended either: the first message says it.
        let mut run = told_two(in_first_code());
        ok(&mut run, Event::Stop);
        ok(&mut run, stopped("code"));
        assert_eq!(ok(&mut run, Event::Continue), []);
        assert_eq!(run.startable(), ["code"]);
        assert!(first_message(&run, "code").contains("Two"));
    }

    #[test]
    fn what_the_user_answered_is_told_until_a_turn_has_read_it() {
        let step = || "code".to_string();
        let mut run = in_code();
        ok(&mut run, end("code", NEEDS));
        let mut refusal = run.clone();
        let places = vec![place("web")];
        ok(
            &mut run,
            Event::ReposAdded {
                step: step(),
                places,
            },
        );
        ok(&mut run, started("code"));
        let actions = ok(&mut run, fail("code", "error", None));
        says(&actions, "code", &["were added", "/w/K-1/web"]);

        let comment = "Not now".into();
        ok(
            &mut refusal,
            Event::ReposRefused {
                step: step(),
                comment,
            },
        );
        ok(&mut refusal, stopped("code"));
        says(&ok(&mut refusal, retry("code")), "code", &["Not now"]);

        let mut run = at_approval();
        ok(&mut run, sent_back());
        let deleted = run.clone();
        ok(&mut run, started("solution"));
        let actions = ok(&mut run, fail("solution", "error", None));
        says(&actions, "solution", &["Smaller, please"]);

        // A new chat knows neither the comment nor what it is about, even when
        // the old one had read it.
        let mut read = deleted.clone();
        turn(&mut read, "solution", QUESTION);
        for mut run in [deleted, read] {
            let chat = "solution".into();
            ok(&mut run, Event::ChatGone { chat });
            ok(&mut run, retry("solution"));
            assert_eq!(run.startable(), ["solution"]);
            for _ in 0..2 {
                let text = first_message(&run, "solution");
                assert!(text.contains("Smaller, please"), "{text}");
                assert!(text.contains("One"), "{text}");
                // The runner asks for the text after this.
                let (step, chat) = ("solution".into(), "new".into());
                let _ = run.apply(Event::Began { step, chat }, 100);
            }
        }
    }

    #[test]
    fn the_task_is_told_until_a_turn_has_read_it() {
        // The start is reported even when `claude` could not be run.
        let mut run = in_first_code();
        ok(&mut run, fail("code", "not_found", None));
        assert_eq!(ok(&mut run, retry("code")), []);
        assert_eq!(run.startable(), ["code"]);
        assert_eq!(run.steps["code"].chat.as_deref(), Some("code"));

        // Tried once more by itself, with the same message.
        let mut run = in_first_code();
        assert_eq!(ok(&mut run, fail("code", "died", None)), []);
        assert_eq!(run.startable(), ["code"]);
        begin(&mut run, "code");
        ok(&mut run, started("code"));
        let actions = ok(&mut run, fail("code", "died", None));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        // The user writes to an agent that never got its task, and is told
        // what it says. Only Try again sends the task.
        let actions = turn(&mut run, "code", QUESTION);
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, Some(Why::Question));
        assert!(run.startable().is_empty());
        ok(&mut run, retry("code"));
        assert_eq!(run.startable(), ["code"]);
        assert!(first_message(&run, "code").contains(TOLD_BEFORE));

        let mut run = in_first_code();
        ok(&mut run, Event::Restarted);
        assert_eq!(ok(&mut run, Event::Continue), []);
        assert_eq!(run.startable(), ["code"]);

        // The user had it read the task; a new solution it cannot know of.
        let mut run = in_first_code();
        ok(&mut run, fail("code", "auth", None));
        ok(&mut run, started("code"));
        let mut knows = run.clone();
        let actions = ok(&mut knows, end("code", CODE));
        assert!(matches!(actions[..], [CheckClean { .. }]));
        clean(&mut knows, "code");
        let actions = turn(&mut knows, "code", "Renamed.");
        assert!(matches!(actions[..], [CheckClean { .. }]));
        turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(ok(&mut run, approved(2)), []);
        says(&ok(&mut run, end("code", CODE)), "code", &["Two"]);
        assert!(run.startable().is_empty());
    }

    const TOLD_BEFORE: &str = "You may have been told this before";

    /// First turns that were cut, each in a way of its own; the user may write.
    fn cut_in_the_first_turn(step: &str) -> Vec<Run> {
        let first = || match step {
            "code" => in_first_code(),
            _ => {
                let mut run = new_run();
                begin(&mut run, step);
                ok(&mut run, started(step));
                run
            }
        };
        let mut in_chat = first();
        ok(&mut in_chat, stopped(step));
        let mut paused = first();
        ok(&mut paused, Event::Pause);
        ok(&mut paused, stopped(step));
        let mut by_stop = first();
        ok(&mut by_stop, Event::Stop);
        ok(&mut by_stop, stopped(step));
        // Waits for its start again, which the pause holds up.
        let mut waits = first();
        ok(&mut waits, Event::Pause);
        ok(&mut waits, fail(step, "died", None));
        is(&waits, step, Waiting, None);
        let mut restarted = first();
        ok(&mut restarted, Event::Restarted);
        vec![in_chat, paused, by_stop, waits, restarted]
    }

    #[test]
    fn a_question_after_a_cut_first_turn_reaches_the_user() {
        for (step, block) in [("solution", proposal("One")), ("code", CODE.into())] {
            for run in cut_in_the_first_turn(step) {
                let mut asks = run.clone();
                let actions = turn(&mut asks, step, QUESTION);
                assert_eq!(actions, [notify(News::NeedsYou, step)], "{step}");
                is(&asks, step, NeedsYou, Some(Why::Question));
                ok(&mut asks, Event::Tick);
                assert!(asks.startable().is_empty());
                // What it never read goes out when the user says so.
                let mut retried = asks.clone();
                ok(&mut retried, retry(step));
                ok(&mut asks, Event::Continue);
                ok(&mut retried, Event::Continue);
                for run in [asks, retried] {
                    assert_eq!(run.startable(), [step]);
                    assert!(first_message(&run, step).contains(TOLD_BEFORE));
                }

                let mut ends = run;
                turn(&mut ends, step, &block);
                if step == "code" {
                    clean(&mut ends, step);
                }
                is(&ends, step, Done, None);
            }
        }
    }

    #[test]
    fn a_question_from_a_step_that_waits_for_another_reaches_the_user() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin_told(&mut run, "code2");
        ok(&mut run, started("code"));
        ok(&mut run, end("code2", BAD));
        is(&run, "code2", Waiting, None);
        let actions = turn(&mut run, "code2", QUESTION);
        assert_eq!(actions, [notify(News::NeedsYou, "code2")]);
        is(&run, "code2", NeedsYou, Some(Why::Question));
        // Written to again, it is still not told to work beside the first.
        assert_eq!(ok(&mut run, started("code2")), []);
        assert!(!run.steps["code2"].owed.is_empty());
        ok(&mut run, end("code2", QUESTION));
        is(&run, "code2", NeedsYou, Some(Why::Question));
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        says(
            &ok(&mut run, Event::Continue),
            "code2",
            &["could not be taken"],
        );
    }

    fn not_taken(chat: &str) -> Event {
        Event::NotTaken {
            chat: chat.into(),
            error: ChatError::new("error", "it died"),
        }
    }

    const LOST: &str = "lost";

    /// The process dies as it is sent what the event leads to; what that leads to.
    /// The end of a turn that runs is still to come.
    fn lost(run: &mut Run, event: Event) -> Vec<Action> {
        let actions = untaken(run, event);
        let [Send { chat, what, .. }] = &actions[..] else {
            panic!("{actions:?}");
        };
        let turn = 1 + ended(run, chat);
        sent(run, chat, LOST.into(), turn, what.clone());
        if run.steps[run.chat_step(chat).unwrap()]
            .live
            .turn_since
            .is_some()
        {
            return Vec::new();
        }
        untaken(run, fail(chat, "died", None))
    }

    /// The code never got the solution that was approved last.
    fn lost_two() -> Run {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(lost(&mut run, approved(2)), []);
        is(&run, "code", Working, None);
        run
    }

    #[test]
    fn a_message_lost_in_a_turn_is_told_after_its_end() {
        // A question it asks without having read it is asked too early.
        for ended in [
            end("code", CODE),
            end("code", QUESTION),
            fail("code", "died", None),
        ] {
            let mut run = lost_two();
            says(&ok(&mut run, ended), "code", &["Two"]);
            is(&run, "code", Working, None);
        }
        // Not again and again.
        let mut run = lost_two();
        let again = lost(&mut run, end("code", QUESTION));
        assert_eq!(again, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed("it died"));
        // A stop waits for the end of the turn all the same.
        let mut run = lost_two();
        ok(&mut run, Event::Stop);
        assert_eq!(ok(&mut run, Event::Continue), []);
        says(&ok(&mut run, stopped("code")), "code", &["Two"]);
    }

    #[test]
    fn a_lost_message_is_not_forgotten_when_another_is_on_its_way() {
        let mut run = at_approval();
        ok(&mut run, started("solution"));
        assert_eq!(lost(&mut run, sent_back()), []);
        let turn = 1 + ended(&run, "solution");
        // Its end is still to be applied when the next message is sent.
        untaken(&mut run, Event::AnalysisRedone { at: 900 });
        taken(&mut run, "solution", turn + 1);
        let id = run.steps["solution"].live.letters[1].id.clone();
        let end = Event::TurnEnded(end_of(turn, "solution", "Hm.", &[]));
        assert_eq!(untaken(&mut run, end), []);
        is(&run, "solution", Working, None);
        let end = Event::TurnEnded(end_of(turn + 1, "solution", QUESTION, &[&id]));
        says(&untaken(&mut run, end), "solution", &["Smaller, please"]);
        is(&run, "solution", Working, None);
    }

    #[test]
    fn a_lost_message_of_the_users_is_no_failure() {
        // The process died before it read what the user wrote in the turn: the
        // chat keeps that, and the answer counts.
        let in_turn = || {
            let mut run = in_code();
            ok(&mut run, started("code"));
            run
        };
        let mut run = in_turn();
        let actions = untaken(&mut run, end("code", CODE));
        assert!(matches!(actions[..], [CheckClean { .. }]));
        let mut run = in_turn();
        let actions = untaken(&mut run, end("code", QUESTION));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, Some(Why::Question));
        assert!(!run.steps["code"].retried);
    }

    #[test]
    fn a_message_lost_outside_a_turn_is_a_failure() {
        let mut run = in_code();
        let again = lost(&mut run, end("code", BAD));
        says(&again, "code", &["could not be taken"]);
        is(&run, "code", Working, None);
        let news = [notify(News::NeedsYou, "code")];
        assert_eq!(untaken(&mut run, not_taken("code")), news);
        is(&run, "code", NeedsYou, failed("it died"));
        let actions = ok(&mut run, retry("code"));
        says(&actions, "code", &["could not be taken"]);

        // The first message is the runner's to send again.
        let mut run = new_run();
        let began = || {
            let (step, chat) = ("solution".into(), "solution".into());
            Event::Began { step, chat }
        };
        untaken(&mut run, began());
        assert_eq!(untaken(&mut run, not_taken("solution")), []);
        is(&run, "solution", Waiting, None);
        untaken(&mut run, began());
        let news = [notify(News::NeedsYou, "solution")];
        assert_eq!(untaken(&mut run, not_taken("solution")), news);
        is(&run, "solution", NeedsYou, failed("it died"));
    }

    #[test]
    fn a_message_refused_in_a_turn_needs_the_user() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        untaken(&mut run, approved(2));
        let chat = "code".into();
        let error = ChatError::new("no_agent", "it is nobody's");
        let refused = Event::NotTaken { chat, error };
        assert_eq!(ok(&mut run, refused), [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, failed("it is nobody's"));
    }

    #[test]
    fn a_message_lost_in_a_discussion_holds_nothing_up() {
        // Nothing runs any more, so there is nothing to stop.
        let mut run = at_approval();
        ok(&mut run, started("solution"));
        assert_eq!(lost(&mut run, end("solution", BAD)), []);
        is(&run, "solution", Done, None);
        assert_eq!(ok(&mut run, Event::Stop), []);
        ok(&mut run, Event::Continue);
        // What the step itself is told is not lost.
        let again = lost(&mut run, sent_back());
        says(&again, "solution", &["Smaller, please"]);

        // The same, sent while the discussion runs.
        let mut run = at_approval();
        ok(&mut run, started("solution"));
        assert_eq!(lost(&mut run, sent_back()), []);
        let actions = ok(&mut run, end("solution", &proposal("One")));
        says(&actions, "solution", &["Smaller, please"]);
    }

    /// The end of the turn `turn`, whose last answer has read `read`.
    fn end_of(turn: u64, chat: &str, text: &str, read: &[&str]) -> TurnEnd {
        TurnEnd {
            turn,
            answers: vec![read_by(text, read)],
            ..TurnEnd::saying(chat, text)
        }
    }

    /// `Two` is sent to the code for this turn, by the id
    /// `code-<turn>-0`; the second one runs.
    fn two_for_turn(turn_of: u64) -> Run {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        says(&untaken(&mut run, approved(2)), "code", &["Two"]);
        taken(&mut run, "code", turn_of);
        run
    }

    #[test]
    fn an_end_that_comes_late_is_no_answer_to_a_new_solution() {
        // The turn was over before the solution was sent, its end not yet told.
        for text in [CODE, QUESTION, BAD, NEEDS] {
            let mut run = two_for_turn(3);
            let late = Event::TurnEnded(end_of(2, "code", text, &[]));
            assert_eq!(untaken(&mut run, late), [], "{text}");
            is(&run, "code", Working, None);
            assert_eq!(run.steps["code"].result, None);
            let (chat, turn) = ("code".to_string(), 3);
            untaken(&mut run, Event::TurnStarted { chat, turn });
            let end = Event::TurnEnded(end_of(3, "code", CODE, &["code-3-0"]));
            assert!(matches!(untaken(&mut run, end)[..], [CheckClean { .. }]));
            assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        }
    }

    #[test]
    fn a_message_that_was_not_read_is_told_again() {
        let mut run = two_for_turn(2);
        let end = Event::TurnEnded(end_of(2, "code", CODE, &[]));
        says(&untaken(&mut run, end), "code", &["Two"]);
        assert_eq!(run.steps["code"].result, None);
    }

    #[test]
    fn a_message_that_waits_is_not_sent_twice() {
        // The turn has failed, and the next one reads the message.
        let mut run = two_for_turn(2);
        let failed = Event::TurnEnded(TurnEnd {
            error: Some(ChatError::new("error", "it failed")),
            waiting: vec!["code-2-0".into()],
            ..end_of(2, "code", "", &[])
        });
        assert_eq!(untaken(&mut run, failed), []);
        is(&run, "code", Working, None);
        let end = Event::TurnEnded(end_of(3, "code", CODE, &["code-2-0"]));
        assert!(matches!(untaken(&mut run, end)[..], [CheckClean { .. }]));
    }

    #[test]
    fn a_letter_says_only_the_solution_it_was_written_with() {
        let mut run = two_for_turn(2);
        turn(&mut run, "solution", &proposal("Three"));
        let actions = untaken(&mut run, approved(3));
        says(&actions, "code", &["Three"]);
        // It is lost, and only the one with `Two` was read.
        untaken(&mut run, not_taken("code"));
        let end = Event::TurnEnded(end_of(2, "code", CODE, &["code-2-0"]));
        says(&untaken(&mut run, end), "code", &["Three"]);
    }

    #[test]
    fn a_result_of_the_turn_that_read_the_news_outlives_a_remark() {
        let mut run = two_for_turn(2);
        let end = TurnEnd {
            answers: vec![read_by(CODE, &["code-2-0"]), read_by("Fine.", &["users"])],
            ..end_of(2, "code", "", &[])
        };
        let actions = untaken(&mut run, Event::TurnEnded(end));
        assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
    }

    #[test]
    fn a_stop_that_comes_as_the_turn_ends_is_still_a_stop() {
        // Both the start and the end of the last turn were on their way.
        let ends = [
            end_of(3, "code", CODE, &["code-3-0"]),
            TurnEnd {
                error: Some(ChatError::new("not_found", "no claude")),
                ..end_of(3, "code", "", &[])
            },
        ];
        for end in ends {
            let mut run = two_for_turn(3);
            untaken(&mut run, Event::TurnEnded(end_of(2, "code", "Hm.", &[])));
            assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
            stops(&mut run, "code", 3);
            let (chat, turn) = ("code".to_string(), 3);
            assert_eq!(untaken(&mut run, Event::TurnStarted { chat, turn }), []);
            assert_eq!(untaken(&mut run, Event::TurnEnded(end)), []);
            is(&run, "code", Interrupted, Some(Why::Stopped));
            assert_eq!(ok(&mut run, Event::Continue).len(), 1);
            is(&run, "code", Working, None);
        }
        // Its end had been applied: there is nothing to wait for.
        let mut run = two_for_turn(2);
        let end = end_of(2, "code", QUESTION, &["code-2-0"]);
        untaken(&mut run, Event::TurnEnded(end));
        ok(&mut run, started("code"));
        assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
        stops(&mut run, "code", 2);
        assert_eq!(run.steps["code"].live.stopping, None);
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
    }

    #[test]
    fn what_was_on_its_way_at_a_restart_may_have_been_told() {
        let after = |run: Run| {
            let json = serde_json::to_string(&run).unwrap();
            let mut run: Run = serde_json::from_str(&json).unwrap();
            assert_eq!(ok(&mut run, Event::Restarted), []);
            run
        };
        let mut run = after(two_for_turn(2));
        is(&run, "code", Interrupted, Some(Why::Restarted));
        let told = ["Two", TOLD_BEFORE];
        says(&ok(&mut run, Event::Continue), "code", &told);
        // The task too: `claude` may have begun with it.
        let mut run = after(in_first_code());
        assert_eq!(ok(&mut run, Event::Continue), []);
        assert_eq!(run.startable(), ["code"]);
        assert!(first_message(&run, "code").contains(TOLD_BEFORE));
        // A step that owes nothing is told nothing more, nor is one that is done.
        let run = after(in_code());
        assert_eq!(run.steps["code"].owed, []);
        assert_eq!(run.steps["solution"].owed, []);
    }

    #[test]
    fn a_stop_counts_the_turns_of_a_new_chat_or_process_anew() {
        // Two turns have ended before.
        let before = || {
            let mut run = in_code();
            ok(&mut run, end("code", QUESTION));
            assert_eq!(run.steps["code"].live.ended, 2);
            run
        };
        let mut restarted = before();
        ok(&mut restarted, Event::Restarted);
        let mut replaced = before();
        let chat = "code".into();
        ok(&mut replaced, Event::ChatGone { chat });
        ok(&mut replaced, retry("code"));
        let (step, chat) = ("code".into(), "code".into());
        untaken(&mut replaced, Event::Began { step, chat });
        for mut run in [restarted, replaced] {
            let (chat, turn) = ("code".to_string(), 1);
            untaken(&mut run, Event::TurnStarted { chat, turn });
            assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
            stops(&mut run, "code", 1);
            assert_eq!(run.steps["code"].live.stopping, Some(1));
            assert_eq!(untaken(&mut run, Event::Continue), []);
        }
    }

    #[test]
    fn a_letter_whose_turn_never_starts_does_not_hang_the_step() {
        let waits = || {
            let mut run = two_for_turn(2);
            let failed = TurnEnd {
                error: Some(ChatError::new("error", "it failed")),
                waiting: vec!["code-2-0".into()],
                ..end_of(2, "code", "", &[])
            };
            assert_eq!(untaken(&mut run, Event::TurnEnded(failed)), []);
            run
        };
        // The process has died.
        let mut run = waits();
        let actions = untaken(&mut run, fail("code", "died", None));
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        says(&ok(&mut run, retry("code")), "code", &["Two"]);
        // Or it only says nothing more.
        let mut run = waits();
        let step = "code".into();
        let news = ok(&mut run, Event::Silent { step });
        assert_eq!(news, [notify(News::Silent, "code")]);
    }

    #[test]
    fn a_failed_correction_leaves_nothing_owed_to_a_step_that_is_done() {
        let mut run = at_approval();
        turn(&mut run, "solution", BAD);
        ok(&mut run, started("solution"));
        ok(&mut run, fail("solution", "limit", Some(500)));
        is(&run, "solution", Done, None);
        let actions = ok(&mut run, sent_back());
        assert_eq!(
            actions,
            [send(
                "solution",
                prompts::sent_back("Smaller, please", false)
            )]
        );
    }

    #[test]
    fn a_silent_chat_is_heard_again() {
        let mut run = in_first_code();
        let step = || "code".to_string();
        let silent = || Event::Silent { step: step() };
        assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
        ignored(&mut run, silent());
        assert_eq!(ok(&mut run, Event::Heard { step: step() }), []);
        assert!(!run.steps["code"].live.silent);
        assert_eq!(ok(&mut run, silent()), [notify(News::Silent, "code")]);
    }

    #[test]
    fn a_silent_step_goes_on_after_a_stop() {
        // Claude never starts what jirmux told it last.
        let mut run = told_two(in_code());
        let step = "code".to_string();
        let news = ok(&mut run, Event::Silent { step });
        assert_eq!(news, [notify(News::Silent, "code")]);
        assert_eq!(ok(&mut run, Event::Stop), [stop("code")]);
        is(&run, "code", Interrupted, Some(Why::Stopped));
        ok(&mut run, stopped("code"));
        assert!(!run.steps["code"].live.silent);
        says(&ok(&mut run, Event::Continue), "code", &["Two"]);
        is(&run, "code", Working, None);
    }

    #[test]
    fn a_cut_turn_that_worked_has_read_its_task() {
        let worked = |stopped: bool| {
            let error = (!stopped).then(|| ChatError::new("died", "it died"));
            Event::TurnEnded(TurnEnd {
                error,
                stopped,
                tokens: 7,
                ..TurnEnd::of("code")
            })
        };
        let mut run = in_first_code();
        assert_eq!(ok(&mut run, worked(false)), [go_on("code")]);
        let mut run = in_first_code();
        ok(&mut run, worked(true));
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);
        let mut run = in_first_code();
        ok(&mut run, Event::Stop);
        ok(&mut run, worked(true));
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
        // The rest may not have been read.
        let mut run = told_two(in_first_code());
        ok(&mut run, worked(true));
        says(&ok(&mut run, retry("code")), "code", &["Two", TOLD_BEFORE]);
    }

    #[test]
    fn repositories_added_later_undo_a_refusal() {
        let mut run = in_code();
        ok(&mut run, end("code", NEEDS));
        let (step, comment) = ("code".to_string(), "Not now".to_string());
        ok(&mut run, Event::ReposRefused { step, comment });
        turn(&mut run, "code", NEEDS);
        let refused = run.clone();
        let (step, places) = ("code".to_string(), vec![place("web")]);
        ok(&mut run, Event::ReposAdded { step, places });
        for (mut run, told) in [(run, false), (refused, true)] {
            let chat = "code".into();
            ok(&mut run, Event::ChatGone { chat });
            ok(&mut run, retry("code"));
            assert_eq!(first_message(&run, "code").contains("Not now"), told);
        }
    }

    #[test]
    fn nothing_sent_makes_two_edit_steps_work_at_once() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin_told(&mut run, "code2");
        let blocked = |run: &Run| {
            is(run, "code", Working, None);
            is(run, "code2", Waiting, None);
            assert!(run.startable().is_empty());
        };
        let freed = |run: &mut Run, part: &str| {
            ok(run, end("code", "Renamed."));
            says(&clean(run, "code"), "code2", &[part]);
        };

        // The user writes to the first one while the second works.
        let mut bad = run.clone();
        ok(&mut bad, started("code"));
        assert_eq!(ok(&mut bad, end("code2", BAD)), []);
        blocked(&bad);
        freed(&mut bad, "could not be taken");

        let mut unclean = run.clone();
        ok(&mut unclean, end("code2", CODE));
        ok(&mut unclean, started("code"));
        assert_eq!(dirty(&mut unclean, "code2"), []);
        blocked(&unclean);
        freed(&mut unclean, "uncommitted changes in: api");

        ok(&mut run, end("code2", NEEDS));
        ok(&mut run, started("code"));
        let mut refusal = run.clone();
        let step = || "code2".to_string();
        let places = vec![place("web")];
        let added = Event::ReposAdded {
            step: step(),
            places,
        };
        assert_eq!(ok(&mut run, added), []);
        blocked(&run);
        freed(&mut run, "/w/K-1/web");
        let comment = "Not now".into();
        let refused = Event::ReposRefused {
            step: step(),
            comment,
        };
        assert_eq!(ok(&mut refusal, refused), []);
        blocked(&refusal);
        freed(&mut refusal, "Not now");
    }

    #[test]
    fn a_dropped_solution_can_be_offered_again() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        // Said again, it is the same offer.
        assert_eq!(turn(&mut run, "solution", &proposal("Two")), []);
        ok(&mut run, Event::OfferDropped);
        let actions = turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(actions, [notify(News::NeedsYou, "solution")]);
        assert_eq!(run.offered.as_ref().unwrap().text, "Two");
        let version = run.solution_version;
        says(&ok(&mut run, approved(version)), "code", &["Two"]);
    }

    #[test]
    fn a_stop_waits_for_the_end_of_its_own_turn() {
        // The end of the turn before the new solution was still on its way.
        let mut run = two_for_turn(3);
        assert_eq!(untaken(&mut run, Event::Stop), [stop("code")]);
        stops(&mut run, "code", 3);
        assert_eq!(untaken(&mut run, Event::Continue), []);
        let late = Event::TurnEnded(end_of(2, "code", CODE, &[]));
        assert_eq!(untaken(&mut run, late), []);
        is(&run, "code", Working, None);
        let own = Event::TurnEnded(TurnEnd {
            stopped: true,
            ..end_of(3, "code", "", &["code-3-0"])
        });
        says(&untaken(&mut run, own), "code", &["Two", TOLD_BEFORE]);
    }

    /// The turn is over, but not the work it has started.
    fn waits(chat: &str, text: &str) -> Event {
        let Event::TurnEnded(end) = end(chat, text) else {
            unreachable!()
        };
        Event::TurnEnded(TurnEnd {
            background: true,
            ..end
        })
    }

    /// The Implementer has ended its turn, and its subagent works.
    fn in_background() -> Run {
        let mut run = in_code();
        assert_eq!(ok(&mut run, waits("code", "I wait for the subagent")), []);
        run
    }

    #[test]
    fn a_step_works_on_while_its_background_work_runs() {
        let mut run = in_background();
        is(&run, "code", Working, None);
        assert_eq!(run.steps["code"].live.turn_since, None);
        // Claude wakes by itself, more than once.
        assert_eq!(turn_with(&mut run, waits("code", "One is left")), []);
        is(&run, "code", Working, None);
        // Paused, it is waited for as any work.
        ok(&mut run, Event::Pause);
        ok(&mut run, started("code"));
        assert!(!run.steps["code"].live.background);
        ok(&mut run, end("code", CODE));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);

        // Without anything left it is a question.
        let mut run = in_background();
        assert_eq!(
            turn(&mut run, "code", QUESTION),
            [notify(News::NeedsYou, "code")]
        );
        is(&run, "code", NeedsYou, Some(Why::Question));
    }

    fn turn_with(run: &mut Run, end: Event) -> Vec<Action> {
        assert_eq!(ok(run, started("code")), []);
        ok(run, end)
    }

    #[test]
    fn background_work_does_not_hold_up_a_result() {
        let mut run = in_code();
        ok(&mut run, waits("code", CODE));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
        let mut run = in_code();
        says(&ok(&mut run, waits("code", BAD)), "code", &["again"]);
        let mut run = in_code();
        ok(&mut run, waits("code", NEEDS));
        assert!(run.asked_for_repos("code").is_ok());
    }

    #[test]
    fn a_turn_claude_starts_is_not_the_users() {
        let mut run = in_code();
        for _ in 0..SEND_BACK {
            says(&ok(&mut run, end("code", BAD)), "code", &["again"]);
            ok(&mut run, started("code"));
        }
        ok(&mut run, waits("code", "I wait"));
        assert_eq!(
            turn(&mut run, "code", BAD),
            [notify(News::NeedsYou, "code")]
        );
        is(&run, "code", NeedsYou, Some(Why::NoBlock));
    }

    #[test]
    fn silent_background_work_is_a_question() {
        let silent = || Event::Silent {
            step: "code".into(),
        };
        let mut run = in_background();
        assert_eq!(ok(&mut run, silent()), [notify(News::NeedsYou, "code")]);
        is(&run, "code", NeedsYou, Some(Why::Question));
        ignored(&mut run, silent());
        // It has come to an end after all.
        ok(&mut run, started("code"));
        is(&run, "code", Working, None);
        ok(&mut run, end("code", CODE));
        assert_eq!(clean(&mut run, "code"), [notify(News::Ready, "ready")]);
    }

    #[test]
    fn background_work_is_stopped() {
        let stop = [StopChat {
            chat: "code".into(),
        }];
        let mut run = in_background();
        assert_eq!(ok(&mut run, Event::Stop), stop);
        is(&run, "code", Interrupted, Some(Why::Stopped));
        // Nothing is sent to a chat that is about to be stopped.
        let mut early = run.clone();
        assert_eq!(ok(&mut early, Event::Continue), []);
        assert_eq!(ok(&mut early, stopped("code")), [go_on("code")]);
        assert_eq!(ok(&mut run, stopped("code")), []);
        is(&run, "code", Interrupted, Some(Why::Stopped));
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);

        // In its chat.
        let mut run = in_background();
        assert_eq!(ok(&mut run, stopped("code")), []);
        is(&run, "code", NeedsYou, Some(Why::Stopped));
        assert_eq!(ok(&mut run, retry("code")), [go_on("code")]);

        // Also of a step that waits for the user, or is done.
        let mut run = in_background();
        ok(
            &mut run,
            Event::Silent {
                step: "code".into(),
            },
        );
        assert_eq!(ok(&mut run, Event::Stop), stop);
        let mut run = in_code();
        ok(&mut run, waits("code", CODE));
        clean(&mut run, "code");
        assert_eq!(ok(&mut run, Event::Stop), stop);
        assert_eq!(ok(&mut run, stopped("code")), []);
        assert!(run.is_ready());
        assert_eq!(ok(&mut run, Event::Stop), []);
    }

    #[test]
    fn background_work_ends_with_its_process() {
        let mut run = in_background();
        assert_eq!(ok(&mut run, fail("code", "died", None)), [go_on("code")]);

        let mut run = in_background();
        assert_eq!(ok(&mut run, Event::Restarted), []);
        is(&run, "code", Interrupted, Some(Why::Restarted));
        assert!(!run.steps["code"].live.background);

        let mut run = in_background();
        let chat = "code".to_string();
        ok(&mut run, Event::ChatGone { chat });
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
        assert!(!run.steps["code"].live.background);
    }

    // ---- the test plan and its check ----

    const PLAN: &str = "```jirmux-result\n{\"points\": [{\"repo\": \"api\", \"check\": \"Empty is refused\"}, {\"repo\": \"api\", \"check\": \"Old names stay\"}]}\n```";
    const OTHER_PLAN: &str = "```jirmux-result\n{\"points\": [{\"repo\": \"api\", \"check\": \"Long is refused\"}]}\n```";
    const PASSED: &str = "```jirmux-result\n{\"points\": [{\"id\": 1, \"verdict\": \"passed\", \"test\": \"TestA\"}, {\"id\": 2, \"verdict\": \"passed\", \"test\": \"TestB\"}]}\n```";
    const MISSING: &str = "```jirmux-result\n{\"points\": [{\"id\": 1, \"verdict\": \"passed\", \"test\": \"TestA\"}, {\"id\": 2, \"verdict\": \"missing\", \"note\": \"Only new names\"}]}\n```";

    fn at(commit: &str) -> Commits {
        Commits::from([("api".into(), commit.into())])
    }

    /// Approved: Unit QA and the Implementer are both in their second turn.
    fn in_both() -> Run {
        let mut run = run_of(Scheme::without_review());
        begin(&mut run, "solution");
        turn(&mut run, "solution", &proposal("One"));
        approve_alone(&mut run);
        assert_eq!(run.startable(), ["test-plan", "code"]);
        begin_told(&mut run, "test-plan");
        begin_told(&mut run, "code");
        run
    }

    /// The step's end, with everything committed at `commit`.
    fn clean_at(run: &mut Run, step: &str, commit: &str) -> Vec<Action> {
        let event = Event::Clean {
            step: step.into(),
            check: check_of(run, step),
            commits: at(commit),
            touched: Vec::new(),
        };
        ok(run, event)
    }

    /// A turn of the check that has run the tests, up to the look at the files.
    fn checks(run: &mut Run, text: &str) {
        ok(run, started("test-check"));
        let Event::TurnEnded(mut end) = end("test-check", text) else {
            unreachable!();
        };
        end.answers[0].ran = vec![Ran {
            command: "cd /w/K-1/api && go test ./...".into(),
            ok: true,
        }];
        let actions = ok(run, Event::TurnEnded(end));
        assert!(matches!(actions[..], [CheckClean { .. }]), "{actions:?}");
    }

    fn begin_check(run: &mut Run) {
        assert_eq!(run.startable(), ["test-check"]);
        let (step, chat) = ("test-check".to_string(), "test-check".to_string());
        assert_eq!(ok(run, Event::Began { step, chat }), [ReadCommits]);
    }

    /// Code is done at `a`, and the check has begun.
    fn in_check() -> Run {
        let mut run = in_both();
        says(
            &ok(&mut run, end("test-plan", PLAN)),
            "code",
            &["1. api: Empty is refused", "2. api: Old names stay"],
        );
        ok(&mut run, end("code", CODE));
        assert_eq!(clean_at(&mut run, "code", "a"), []);
        assert_eq!(run.startable(), ["test-check"]);
        begin_check(&mut run);
        run
    }

    /// The check has found that a test is missing.
    fn with_findings() -> Run {
        let mut run = in_check();
        checks(&mut run, MISSING);
        assert_eq!(
            clean_at(&mut run, "test-check", "a"),
            [notify(News::NeedsYou, "test-check")]
        );
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
        assert_eq!(run.findings_to("test-check"), Some("Implementer"));
        run
    }

    fn of(step: &str) -> String {
        step.into()
    }

    // ---- code that changes stored data ----

    fn touched(file: &str) -> Touched {
        Touched {
            repo: "api".into(),
            file: file.into(),
            sign: "DROP TABLE a".into(),
        }
    }

    /// As one whose solution the user approved after the hand-over.
    fn in_both_handed() -> Run {
        let mut run = in_both();
        run.factory = Some(HandOver {
            at: 1,
            analysis_at: 5,
            hold: Some(Hold::Decisions),
            fixes: false,
        });
        ok(&mut run, end("test-plan", PLAN));
        run
    }

    /// The Implementer ends, with these files changed.
    fn code_with(run: &mut Run, files: &[&str]) -> Vec<Action> {
        ok(run, end("code", CODE));
        let event = Event::Clean {
            step: of("code"),
            check: check_of(run, "code"),
            commits: at("a"),
            touched: files.iter().map(|f| touched(f)).collect(),
        };
        ok(run, event)
    }

    fn seen_data() -> Event {
        Event::StoredDataSeen { step: of("code") }
    }

    #[test]
    fn code_that_changes_stored_data_waits_before_the_checks() {
        let mut run = in_both_handed();
        assert!(run.looks_for_data("code") && !run.looks_for_data("test-check"));
        let actions = code_with(&mut run, &["1.sql"]);
        assert_eq!(actions, [notify(News::NeedsYou, "code")]);
        let files = vec![touched("1.sql")];
        is(&run, "code", NeedsYou, Some(Why::StoredData { files }));
        assert_eq!(run.startable(), Vec::<String>::new());
        // A restart does not let it through.
        ok(&mut run, Event::Restarted);
        assert_eq!(run.startable(), Vec::<String>::new());
        assert_eq!(ok(&mut run, seen_data()), []);
        is(&run, "code", Done, None);
        assert_eq!(run.startable(), ["test-check"]);
        refused(&mut run, seen_data());
    }

    #[test]
    fn the_same_files_are_not_asked_about_twice() {
        let mut run = in_both_handed();
        code_with(&mut run, &["1.sql"]);
        ok(&mut run, seen_data());
        ok(&mut run, started("code"));
        assert_eq!(code_with(&mut run, &["1.sql"]), []);
        is(&run, "code", Done, None);
        ok(&mut run, started("code"));
        code_with(&mut run, &["1.sql", "2.sql"]);
        // Only what is new.
        let files = vec![touched("2.sql")];
        is(&run, "code", NeedsYou, Some(Why::StoredData { files }));
    }

    #[test]
    fn what_came_meanwhile_is_told_first() {
        let mut run = in_both_handed();
        code_with(&mut run, &["1.sql"]);
        ok(&mut run, started("test-plan"));
        ok(&mut run, end("test-plan", OTHER_PLAN));
        is(
            &run,
            "code",
            NeedsYou,
            Some(Why::StoredData {
                files: vec![touched("1.sql")],
            }),
        );
        says(&ok(&mut run, seen_data()), "code", &["Long is refused"]);
        is(&run, "code", Working, None);
    }

    #[test]
    fn not_without_a_hand_over() {
        let mut run = in_both();
        ok(&mut run, end("test-plan", PLAN));
        assert!(!run.looks_for_data("code"));
        assert_eq!(code_with(&mut run, &["1.sql"]), []);
        is(&run, "code", Done, None);
    }

    #[test]
    fn a_task_is_ready_once_its_tests_are_checked() {
        let mut run = in_check();
        let first = first_message(&run, "test-check");
        for part in ["api: /w/K-1/api, from abc", "1. api: Empty is refused"] {
            assert!(first.contains(part), "{first}");
        }
        checks(&mut run, PASSED);
        assert!(!run.is_ready());
        assert_eq!(
            clean_at(&mut run, "test-check", "a"),
            [notify(News::Ready, "ready")]
        );
        assert!(run.is_ready() && !run.steps["test-check"].accepted);
    }

    #[test]
    fn code_waits_for_the_plan_and_reports_again() {
        let mut run = in_both();
        assert_eq!(ok(&mut run, end("code", CODE)), []);
        is(&run, "code", Waiting, None);
        assert_eq!(run.waits_for("code"), Some(WaitsFor::TestPlan));
        assert_eq!(run.startable(), [""; 0]);
        // A remark of the user's changes nothing of that.
        assert_eq!(turn(&mut run, "code", "Sure."), []);
        is(&run, "code", Waiting, None);
        let actions = ok(&mut run, end("test-plan", PLAN));
        says(&actions, "code", &["Empty is refused"]);
        is(&run, "code", Working, None);
        assert_eq!(turn(&mut run, "code", CODE).len(), 1);
        clean_at(&mut run, "code", "a");
        is(&run, "code", Done, None);
    }

    #[test]
    fn a_result_from_before_the_plan_was_read_is_asked_for_again() {
        let mut run = in_both();
        untaken(&mut run, end("test-plan", PLAN));
        // The code was done before the plan could be sent.
        says(
            &ok(&mut run, end("code", CODE)),
            "code",
            &["Empty is refused"],
        );
        is(&run, "code", Working, None);
    }

    #[test]
    fn a_plan_that_is_ready_first_is_in_the_first_message() {
        let mut run = run_of(Scheme::without_review());
        begin(&mut run, "solution");
        turn(&mut run, "solution", &proposal("One"));
        ok(&mut run, approved(1));
        begin(&mut run, "test-plan");
        assert_eq!(turn(&mut run, "test-plan", PLAN), []);
        let first = first_message(&run, "code");
        assert_eq!(first.matches("Empty is refused").count(), 1, "{first}");
        // It has begun, and is told of a change alone.
        begin_told(&mut run, "code");
        assert_eq!(turn(&mut run, "test-plan", PLAN), []);
        let actions = turn(&mut run, "test-plan", OTHER_PLAN);
        says(&actions, "code", &["Long is refused"]);
    }

    #[test]
    fn a_plan_changed_later_reopens_the_code_and_the_check() {
        let mut run = in_check();
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "a");
        let actions = turn(&mut run, "test-plan", OTHER_PLAN);
        says(&actions, "code", &["Long is refused"]);
        is(&run, "test-check", Waiting, None);
        assert!(!run.is_ready());
        turn(&mut run, "code", CODE);
        // At the same commits: the plan is another one all the same.
        let actions = clean_at(&mut run, "code", "a");
        assert_eq!(actions[0], ReadCommits);
        says(
            &actions[1..],
            "test-check",
            &["no longer counts", "Long is"],
        );
    }

    #[test]
    fn a_plan_without_points_needs_no_check() {
        let mut run = in_both();
        let none = "```jirmux-result\n{\"points\": [], \"text\": \"Only configs\"}\n```";
        ok(&mut run, end("test-plan", none));
        ok(&mut run, end("code", CODE));
        assert_eq!(
            clean_at(&mut run, "code", "a"),
            [notify(News::Ready, "ready")]
        );
        assert!(run.steps["test-check"].chat.is_none());
        // Until it has some.
        turn(&mut run, "test-plan", PLAN);
        turn(&mut run, "code", CODE);
        clean_at(&mut run, "code", "a");
        assert_eq!(run.startable(), ["test-check"]);
    }

    #[test]
    fn a_plan_about_another_repository_is_sent_back() {
        let mut run = in_both();
        let bad = PLAN.replace("api", "web");
        says(
            &ok(&mut run, end("test-plan", &bad)),
            "test-plan",
            &["`web`"],
        );
        assert_eq!(run.test_plan(), None);
        turn(&mut run, "test-plan", &bad);
        turn(&mut run, "test-plan", &bad);
        assert!(matches!(
            &run.steps["test-plan"].why,
            Some(Why::Failed { message }) if message.contains("`web`")
        ));
    }

    #[test]
    fn a_check_without_proof_is_sent_back() {
        let mut run = in_check();
        let actions = turn(&mut run, "test-check", PASSED);
        assert_eq!(actions.len(), 1);
        says(&actions, "test-check", &["no test command that counts ran"]);
        // What ran in a turn before counts too.
        checks(&mut run, "I ran them.\n```jirmux-result\n{\"points\": []}\n```".replace("[]", "[{\"id\": 1, \"verdict\": \"passed\", \"test\": \"A\"}, {\"id\": 2, \"verdict\": \"passed\", \"test\": \"B\"}]").as_str());
        clean_at(&mut run, "test-check", "a");
        assert!(run.is_ready());
    }

    #[test]
    fn findings_go_to_the_implementer_and_all_is_checked_again() {
        let mut run = with_findings();
        let step = of("test-check");
        let actions = ok(&mut run, Event::SendFindings { step });
        let parts = ["2. api: Old names stay: no test checks it; Only new names"];
        assert_eq!(run.findings_to("test-check"), None);
        says(&actions, "code", &parts);
        is(&run, "code", Working, None);
        is(&run, "test-check", Waiting, None);
        turn(&mut run, "code", CODE);
        let actions = clean_at(&mut run, "code", "b");
        says(&actions[1..], "test-check", &["no longer counts"]);
        // What ran before does not count.
        let actions = turn(&mut run, "test-check", PASSED);
        says(&actions, "test-check", &["no test command that counts ran"]);
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "b");
        assert!(run.is_ready());
    }

    #[test]
    fn an_implementer_who_changes_nothing_leaves_the_findings() {
        let mut run = with_findings();
        let step = of("test-check");
        ok(&mut run, Event::SendFindings { step });
        turn(&mut run, "code", CODE);
        assert_eq!(
            clean_at(&mut run, "code", "a"),
            [notify(News::NeedsYou, "test-check")]
        );
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
    }

    #[test]
    fn findings_can_be_accepted_or_checked_again() {
        let mut run = with_findings();
        let step = of("test-check");
        let actions = ok(&mut run, Event::AcceptFindings { step: step.clone() });
        assert_eq!(actions, [notify(News::Ready, "ready")]);
        assert!(run.steps["test-check"].accepted);
        refused(&mut run, Event::SendFindings { step: step.clone() });
        refused(&mut run, Event::AcceptFindings { step });
        // A remark to the Implementer that changes nothing leaves it so.
        turn(&mut run, "code", "You are welcome.");
        clean_at(&mut run, "code", "a");
        assert!(run.is_ready() && run.steps["test-check"].accepted);
        // One that does has all checked again.
        turn(&mut run, "code", "Done.");
        let actions = clean_at(&mut run, "code", "b");
        says(&actions[1..], "test-check", &["no longer counts"]);
        assert!(!run.is_ready());

        let mut run = with_findings();
        let step = of("test-check");
        let actions = ok(&mut run, Event::Retry { step });
        assert_eq!(actions[0], ReadCommits);
        says(&actions[1..], "test-check", &["no longer counts"]);
        assert_eq!(run.steps["test-check"].result, None);
    }

    #[test]
    fn a_question_about_the_findings_leaves_them() {
        let mut run = with_findings();
        assert_eq!(ok(&mut run, started("test-check")), [ReadCommits]);
        is(&run, "test-check", Working, None);
        ok(&mut run, end("test-check", "Because of that."));
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
        ok(&mut run, started("test-check"));
        ok(&mut run, stopped("test-check"));
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
        // Stopped here: Continue brings them back, and asks nobody.
        ok(&mut run, started("test-check"));
        ok(&mut run, Event::Stop);
        ok(&mut run, stopped("test-check"));
        is(&run, "test-check", Interrupted, Some(Why::Stopped));
        assert_eq!(
            ok(&mut run, Event::Continue),
            [notify(News::NeedsYou, "test-check")]
        );
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
    }

    #[test]
    fn code_that_changed_under_the_check_was_not_checked() {
        let mut run = in_check();
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "b");
        let failed = |run: &Run, part: &str| match &run.steps["test-check"].why {
            Some(Why::Failed { message }) => assert!(message.contains(part), "{message}"),
            why => panic!("{why:?}"),
        };
        failed(&run, "New commits came while it worked, in: api");
        let step = of("test-check");
        let actions = ok(&mut run, Event::Retry { step: step.clone() });
        says(&actions[1..], "test-check", &["no longer counts"]);
        checks(&mut run, PASSED);
        // It cannot put it right itself.
        assert_eq!(
            dirty(&mut run, "test-check"),
            [notify(News::NeedsYou, "test-check")]
        );
        failed(&run, "Files changed while it worked, in: api");
        ok(&mut run, Event::Retry { step });
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "b");
        assert!(run.is_ready());
    }

    #[test]
    fn commits_made_before_the_check_are_checked() {
        let mut run = in_check();
        // The answer to `ReadCommits`.
        ok(&mut run, Event::Commits(at("mine"), Ok(Vec::new())));
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "mine");
        assert!(run.is_ready());
    }

    #[test]
    fn a_remark_to_the_implementer_stops_the_check() {
        let mut run = in_check();
        turn(&mut run, "test-check", QUESTION);
        ok(&mut run, started("test-check"));
        let actions = ok(&mut run, started("code"));
        assert!(matches!(&actions[..], [StopChat { chat }] if chat == "test-check"));
        is(&run, "test-check", Waiting, None);
        ok(&mut run, stopped("test-check"));
        assert_eq!(run.startable(), [""; 0]);
        ok(&mut run, end("code", "Fixed a typo."));
        let actions = clean_at(&mut run, "code", "b");
        says(&actions[1..], "test-check", &["no longer counts"]);
    }

    #[test]
    fn a_new_solution_has_the_tests_planned_anew() {
        let mut run = in_check();
        turn(&mut run, "solution", &proposal("Two"));
        let actions = ok(&mut run, approved(2));
        let to = |chat: &str| {
            let mut sent = actions.iter();
            sent.any(
                |a| matches!(a, Send { chat: c, text, .. } if c == chat && text.contains("Two")),
            )
        };
        assert!(to("test-plan") && to("code"), "{actions:?}");
        is(&run, "test-check", Waiting, None);
        turn(&mut run, "code", CODE);
        is(&run, "code", Waiting, None);
        says(&turn(&mut run, "test-plan", PLAN), "code", &["Empty is"]);
    }

    /// Ready at `a`; then the code is changed, and the check is asked for anew.
    fn in_recheck() -> Run {
        let mut run = in_check();
        checks(&mut run, PASSED);
        clean_at(&mut run, "test-check", "a");
        assert!(run.is_ready());
        turn(&mut run, "code", "Done.");
        let actions = clean_at(&mut run, "code", "b");
        says(&actions[1..], "test-check", &["no longer counts"]);
        run
    }

    #[test]
    fn an_old_verdict_does_not_outlive_a_change() {
        let mut run = in_recheck();
        turn(&mut run, "test-check", "All is well.");
        is(&run, "test-check", NeedsYou, Some(Why::Question));

        let mut run = in_recheck();
        for _ in 0..=SEND_BACK {
            turn(&mut run, "test-check", PASSED);
        }
        let why = &run.steps["test-check"].why;
        assert!(matches!(why, Some(Why::Failed { .. })), "{why:?}");
        let step = of("test-check");
        ok(&mut run, Event::Retry { step });
        is(&run, "test-check", Working, None);

        let mut run = in_recheck();
        turn(&mut run, "test-check", QUESTION);
        ok(&mut run, started("test-check"));
        ok(&mut run, stopped("test-check"));
        is(&run, "test-check", NeedsYou, Some(Why::Stopped));
    }

    #[test]
    fn a_reopened_check_owes_a_result_after_a_change() {
        for through_code in [false, true] {
            let mut run = in_check();
            checks(&mut run, PASSED);
            clean_at(&mut run, "test-check", "a");
            ok(&mut run, started("test-check"));
            if through_code {
                ok(&mut run, started("code"));
                ok(&mut run, stopped("test-check"));
                ok(&mut run, end("code", "Done."));
                clean_at(&mut run, "code", "b");
            } else {
                ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
                // The one of the user's.
                ok(&mut run, end("test-check", "Because."));
                ok(&mut run, started("test-check"));
            }
            ok(&mut run, end("test-check", "All is well."));
            is(&run, "test-check", NeedsYou, Some(Why::Question));
        }
    }

    #[test]
    fn a_question_in_a_paused_run_leaves_what_was_accepted() {
        let mut run = with_findings();
        let step = of("test-check");
        ok(&mut run, Event::AcceptFindings { step });
        ok(&mut run, started("code"));
        ok(&mut run, Event::Pause);
        ok(&mut run, end("code", "Because."));
        clean_at(&mut run, "code", "a");
        is(&run, "test-check", Waiting, None);
        assert_eq!(ok(&mut run, started("test-check")), [ReadCommits]);
        ok(&mut run, end("test-check", "Because of that."));
        assert!(run.is_ready() && run.steps["test-check"].accepted);
    }

    #[test]
    fn a_check_cut_by_a_restart_is_told_of_the_change() {
        let mut run = in_check();
        ok(&mut run, started("test-check"));
        let mut run = run.at_rest();
        ok(&mut run, Event::Restarted);
        ok(&mut run, started("code"));
        ok(&mut run, Event::Continue);
        ok(&mut run, end("code", "Done."));
        clean_at(&mut run, "code", "b");
        assert_eq!(run.startable(), ["test-check"]);
        let first = first_message(&run, "test-check");
        assert!(first.contains("no longer counts"), "{first}");
        assert!(!first.contains("where you stopped"), "{first}");
    }

    #[test]
    fn a_check_cut_in_its_first_turn_is_told_of_new_commits() {
        // By a restart.
        let mut run = in_check();
        ok(&mut run, started("test-check"));
        let mut run = run.at_rest();
        ok(&mut run, Event::Restarted);
        ok(&mut run, Event::Continue);
        begin_check(&mut run);
        let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
        says(&actions[1..], "test-check", &["no longer counts"]);

        // By the death of its process, twice; then the user writes to it.
        let mut run = in_check();
        for again in [true, false] {
            ok(&mut run, started("test-check"));
            let Event::TurnEnded(mut end) = fail("test-check", "died", None) else {
                unreachable!();
            };
            end.answers = vec![TurnAnswer {
                ran: vec![Ran {
                    command: "cd /w/K-1/api && go test".into(),
                    ok: true,
                }],
                ..TurnAnswer::default()
            }];
            ok(&mut run, Event::TurnEnded(end));
            assert_eq!(run.steps["test-check"].ran.len(), 1);
            if again {
                begin_check(&mut run);
            }
        }
        ok(&mut run, started("test-check"));
        ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
        assert_eq!(run.steps["test-check"].ran, []);
        let actions = ok(&mut run, end("test-check", PASSED));
        let looks = |a: &Action| matches!(a, CheckClean { .. });
        assert!(!actions.iter().any(looks), "{actions:?}");
        assert!(!run.is_ready());
        assert!(first_message(&run, "test-check").contains("no longer counts"));
    }

    #[test]
    fn a_check_put_off_in_its_first_turn_is_told_why() {
        for plan_changes in [false, true] {
            let mut run = in_check();
            ok(&mut run, started("test-check"));
            if plan_changes {
                turn(&mut run, "test-plan", OTHER_PLAN);
            } else {
                ok(&mut run, started("code"));
            }
            is(&run, "test-check", Waiting, None);
            // It had read its task by then.
            let Event::TurnEnded(mut end) = stopped("test-check") else {
                unreachable!();
            };
            end.tokens = 10;
            ok(&mut run, Event::TurnEnded(end));
            turn(&mut run, "code", CODE);
            let actions = clean_at(&mut run, "code", "b");
            let plan = ["Empty is refused", "Long is refused"][usize::from(plan_changes)];
            says(&actions[1..], "test-check", &["no longer counts", plan]);
            let text = prompts::owed(&run, "test-check", &[Owed::Recheck, Owed::GoOn]);
            assert!(!text.contains("where you stopped"), "{text}");
        }
    }

    #[test]
    fn commits_made_while_the_check_stood_are_checked() {
        let mut run = in_check();
        ok(&mut run, started("test-check"));
        let Event::TurnEnded(mut end) = fail("test-check", "limit", Some(500)) else {
            unreachable!();
        };
        end.tokens = 10;
        end.answers = vec![TurnAnswer {
            ran: vec![Ran {
                command: "cd /w/K-1/api && go test".into(),
                ok: true,
            }],
            ..TurnAnswer::default()
        }];
        ok(&mut run, Event::TurnEnded(end));
        assert_eq!(run.steps["test-check"].ran.len(), 1);
        run.apply(Event::Tick, 600).unwrap();
        is(&run, "test-check", Working, None);
        // The same ones change nothing.
        assert_eq!(ok(&mut run, Event::Commits(at("a"), Ok(Vec::new()))), []);
        let actions = ok(&mut run, Event::Commits(at("b"), Ok(Vec::new())));
        says(&actions[1..], "test-check", &["no longer counts"]);
        assert_eq!(run.steps["test-check"].ran, []);

        // The user puts right by hand what was found, and says so in the chat.
        let mut run = with_findings();
        ok(&mut run, started("test-check"));
        let actions = ok(&mut run, Event::Commits(at("mine"), Ok(Vec::new())));
        says(&actions[1..], "test-check", &["no longer counts"]);
        assert_eq!(run.steps["test-check"].result, None);
    }

    #[test]
    fn an_accepted_check_outlives_a_restart_of_the_code() {
        let mut run = with_findings();
        let step = of("test-check");
        ok(&mut run, Event::AcceptFindings { step });
        ok(&mut run, started("code"));
        let mut run = run.at_rest();
        ok(&mut run, Event::Restarted);
        ok(&mut run, Event::Continue);
        turn(&mut run, "code", CODE);
        clean_at(&mut run, "code", "a");
        assert!(run.is_ready() && run.steps["test-check"].accepted);
    }

    #[test]
    fn an_answer_in_the_chat_of_a_check_put_off_asks_nobody() {
        let mut run = in_recheck();
        turn(&mut run, "test-check", QUESTION);
        ok(&mut run, started("code"));
        is(&run, "test-check", Waiting, None);
        assert_eq!(turn(&mut run, "test-check", "Because."), []);
        is(&run, "test-check", Waiting, None);
    }

    #[test]
    fn code_with_a_new_solution_to_make_does_not_wait_for_the_plan() {
        let mut run = in_both();
        turn(&mut run, "solution", &proposal("Two"));
        turn(&mut run, "code", CODE);
        assert_eq!(run.waits_for("code"), Some(WaitsFor::TestPlan));
        ok(&mut run, Event::Pause);
        ok(&mut run, approved(2));
        assert_eq!(run.waits_for("code"), Some(WaitsFor::Continue));
    }

    #[test]
    fn points_added_to_an_empty_plan_are_checked_without_receives() {
        let mut run = in_both();
        for step in &mut run.scheme.steps {
            if let PipeKind::Agent { receives, .. } = &mut step.kind {
                receives.clear();
            }
        }
        let none = "```jirmux-result\n{\"points\": [], \"text\": \"Only configs\"}\n```";
        turn(&mut run, "test-plan", none);
        turn(&mut run, "code", CODE);
        clean_at(&mut run, "code", "a");
        assert!(run.is_ready());
        turn(&mut run, "test-plan", PLAN);
        assert!(!run.is_ready());
        assert_eq!(run.startable(), ["test-check"]);
    }

    #[test]
    fn a_plan_held_by_a_limit_is_told_the_new_solution_after_it() {
        let mut run = in_both();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, fail("test-plan", "limit", Some(500)));
        let actions = ok(&mut run, approved(2));
        let to_plan = |a: &Action| matches!(a, Send { chat, .. } if chat == "test-plan");
        assert!(!actions.iter().any(to_plan), "{actions:?}");
        assert_eq!(run.steps["test-plan"].state, Interrupted);
        assert_eq!(run.steps["test-plan"].owed, [Owed::Solution]);
    }

    #[test]
    fn only_test_commands_are_kept_and_each_once() {
        let mut run = in_check();
        for _ in 0..2 {
            checks(&mut run, MISSING);
            clean_at(&mut run, "test-check", "a");
        }
        assert_eq!(run.steps["test-check"].ran.len(), 1);
    }

    #[test]
    fn a_restart_leaves_the_check_for_continue() {
        let mut run = with_findings().at_rest();
        ok(&mut run, Event::Restarted);
        is(&run, "test-check", NeedsYou, Some(Why::Tests));
        let mut run = in_check().at_rest();
        ok(&mut run, Event::Restarted);
        is(&run, "test-check", Interrupted, Some(Why::Restarted));
        // What stands in `run.json` is what was there.
        let json = serde_json::to_string(&run).unwrap();
        assert_eq!(serde_json::from_str::<Run>(&json).unwrap(), run.at_rest());
    }

    #[test]
    fn findings_reach_a_new_chat_of_the_implementer() {
        let mut run = with_findings();
        let chat = of("code");
        ok(&mut run, Event::ChatGone { chat: chat.clone() });
        let step = of("test-check");
        untaken(&mut run, Event::SendFindings { step });
        ok(&mut run, Event::ChatMissing { chat });
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
        ok(&mut run, Event::Retry { step: of("code") });
        assert_eq!(run.startable(), ["code"]);
        let first = first_message(&run, "code");
        assert!(first.contains("Only new names"), "{first}");
    }

    /// The block of a research; a point is settled when `agreed` is not empty.
    fn research(text: &str, points: &[(u32, &str)]) -> String {
        let points = points.iter().map(|(id, agreed)| {
            serde_json::json!({"id": id, "question": format!("Q{id}?"), "agreed": agreed})
        });
        let points: Vec<_> = points.collect();
        let json = serde_json::json!({"text": text, "points": points, "summary": "S"});
        format!("```jirmux-result\n{json}\n```")
    }

    fn analytics() -> Run {
        let mut run = run_of(Scheme::analytics());
        run.issue.kind = TaskKind::Analytics;
        run
    }

    /// The research of one open point waits for the user, who has not asked for it.
    fn researched() -> Run {
        let mut run = analytics();
        begin(&mut run, "research");
        let actions = turn(&mut run, "research", &research("One", &[(1, "")]));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        run
    }

    fn research_accepted(version: u32) -> Event {
        Event::ResearchAccepted { version }
    }

    fn accepted_research() -> Run {
        let mut run = researched();
        let actions = ok(&mut run, research_accepted(1));
        assert_eq!(actions, [notify(News::Ready, "ready")]);
        run
    }

    #[test]
    fn only_the_user_accepts_a_research() {
        let mut run = researched();
        assert!(!run.counts_for_user());
        // Handed over it only counts: no rule looks at it, and what is on the
        // screen is not told as news.
        assert_eq!(ok(&mut run, Event::HandOver), []);
        assert!(run.counts_for_user());
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        refused(&mut run, research_accepted(2));
        refused(&mut run, approved(1));
        let actions = ok(&mut run, research_accepted(1));
        assert_eq!(actions, [notify(News::Ready, "ready")]);
        assert!(run.is_ready() && run.places.is_empty() && run.approved.is_none());
        refused(&mut run, research_accepted(1));
        // The user's click is a hand-over by itself.
        assert!(accepted_research().factory.is_some());
        // Handed over while it is made: the same end.
        let mut run = analytics();
        ok(&mut run, Event::HandOver);
        begin(&mut run, "research");
        let actions = turn(&mut run, "research", &research("One", &[]));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
    }

    #[test]
    fn a_research_goes_on_in_its_chat() {
        let mut run = accepted_research();
        // A mere talk, and the same said again.
        turn(&mut run, "research", QUESTION);
        turn(&mut run, "research", &research("One", &[(1, "")]));
        assert!(run.is_ready() && run.solution_version == 1);
        let actions = turn(
            &mut run,
            "research",
            &research("Two", &[(1, "Yes"), (2, "")]),
        );
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        assert!(!run.is_ready() && run.solution_version == 2);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        // Another one while the user looks.
        let actions = turn(
            &mut run,
            "research",
            &research("Three", &[(1, "Yes"), (2, "")]),
        );
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        refused(&mut run, research_accepted(2));
        ok(&mut run, research_accepted(3));
        assert!(run.is_ready());
        assert_eq!(run.filed, Some(false));
    }

    #[test]
    fn a_research_is_sent_back() {
        let mut run = researched();
        let actions = ok(&mut run, sent_back());
        let told = prompts::sent_back("Smaller, please", true);
        assert_eq!(actions, [send("research", told)]);
        is(&run, "approval", Waiting, None);
    }

    #[test]
    fn a_research_keeps_its_points() {
        let mut run = researched();
        // In a discussion: what there is stays.
        let actions = turn(&mut run, "research", &research("Two", &[(2, "")]));
        let [Send { text, .. }] = &actions[..] else {
            panic!("{actions:?}");
        };
        assert!(text.contains("`points` has lost 1"), "{text}");
        assert_eq!(run.research().unwrap().text, "One");
        // The user is told when it goes on so, also of one that was accepted.
        for (mut run, turns) in [(run.clone(), 2), (accepted_research(), 3)] {
            for _ in 0..turns {
                turn(&mut run, "research", &research("Two", &[(2, "")]));
            }
            let why = &run.steps["research"].why;
            assert!(matches!(why, Some(Why::Failed { .. })), "{why:?}");
            assert!(!run.is_ready() && !run.is("approval", NeedsYou));
            let version = run.solution_version;
            assert!(run.apply(research_accepted(version), 20).is_err());
            turn(&mut run, "research", &research("Two", &[(1, "Yes")]));
            is(&run, "approval", NeedsYou, Some(Why::Approval));
            assert_eq!(run.research().unwrap().text, "Two");
        }
        // At work it is told so too, and the user in the end.
        ok(&mut run, sent_back());
        for _ in 0..2 {
            turn(&mut run, "research", &research("Two", &[]));
            is(&run, "research", Working, None);
        }
        turn(&mut run, "research", &research("Two", &[]));
        let why = run.steps["research"].why.clone();
        assert!(
            matches!(&why, Some(Why::Failed { message }) if message.contains("has lost 1")),
            "{why:?}"
        );
        // A new chat has to know them.
        let first = first_message(&run, "research");
        assert!(first.contains("1. Q1?"), "{first}");
    }

    #[test]
    fn a_new_analysis_reaches_the_research_until_it_is_accepted() {
        let mut run = researched();
        let actions = ok(&mut run, Event::AnalysisRedone { at: 20 });
        let told = prompts::analysis_redone(true);
        assert_eq!(actions, [send("research", told)]);
        let mut run = accepted_research();
        assert_eq!(ok(&mut run, Event::AnalysisRedone { at: 20 }), []);
        assert!(run.task_changed && run.is_ready());
        turn(&mut run, "research", &research("Two", &[(1, "")]));
        assert!(run.task_changed);
        ok(&mut run, research_accepted(2));
        assert!(!run.task_changed);
    }

    #[test]
    fn a_task_of_another_kind_gets_no_code() {
        // Tagged once the solution was there.
        let mut run = at_approval();
        run.issue.kind = TaskKind::Analytics;
        assert!(run.is_other_kind());
        refused(&mut run, approved(1));
        // While the rule looks at it.
        let mut run = checking();
        run.issue.kind = TaskKind::Analytics;
        ok(&mut run, accepted(1, 1));
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        assert!(run.places.is_empty());
        let mut run = researched();
        run.issue.kind = TaskKind::Dev;
        refused(&mut run, research_accepted(1));
        // One that is approved goes on.
        let mut run = in_first_code();
        run.issue.kind = TaskKind::Analytics;
        assert!(!run.is_other_kind());
    }

    /// The block of a solution with one decision, which `reversible` makes clear.
    fn choosing(text: &str, reversible: bool) -> String {
        let decision = format!(
            r#"{{"question": "Where?", "options": ["here", "there"], "recommended": 1,
                "reversible": {reversible}, "in_scope": true}}"#
        );
        proposal(text).replace("\"decisions\": []", &format!("\"decisions\": [{decision}]"))
    }

    /// Handed over in the first turn of the Architect.
    fn handed_over() -> Run {
        let mut run = new_run();
        begin(&mut run, "solution");
        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, Event::HandOver), []);
        run
    }

    fn accepted(version: u32, check: u32) -> Event {
        Event::Accepted {
            version,
            check,
            places: vec![place("api")],
        }
    }

    fn accept(version: u32, check: u32) -> Action {
        Accept { version, check }
    }

    fn held(run: &Run) -> Option<&Hold> {
        run.factory.as_ref().unwrap().hold.as_ref()
    }

    fn change(version: u32, decision: u32, option: u32) -> Event {
        Event::ChangeDecision {
            version,
            decision,
            option,
        }
    }

    /// Handed over, and jirmux checks the first solution.
    fn checking() -> Run {
        let mut run = handed_over();
        let actions = ok(&mut run, end("solution", &choosing("One", true)));
        assert_eq!(actions, [accept(1, 1)]);
        run
    }

    #[test]
    fn a_clear_solution_is_accepted_by_rule() {
        let mut run = checking();
        is(&run, "approval", Waiting, None);
        assert_eq!(run.waits_for("approval"), Some(WaitsFor::Rule));
        // Asked once.
        assert_eq!(ok(&mut run, Event::Tick), []);
        refused(&mut run, approved(1));
        assert_eq!(ok(&mut run, accepted(1, 1)), []);
        is(&run, "approval", Done, None);
        assert!(!run.choices[0].by_user);
        assert_eq!(run.places, [place("api")]);
        assert_eq!(run.startable(), ["code"]);
        let first = first_message(&run, "code");
        assert!(first.contains("Decided: Where?: here"), "{first}");
    }

    #[test]
    fn stored_data_holds_a_clear_solution() {
        let mut run = handed_over();
        let text = choosing("A migration drops the visits", true);
        let actions = ok(&mut run, end("solution", &text));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        let words = vec!["migration".to_string()];
        assert_eq!(held(&run), Some(&Hold::StoredData { words }));
        // Later it is still theirs.
        ok(&mut run, sent_back());
        ok(&mut run, end("solution", &choosing("One", true)));
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(run.hold(), None);
    }

    #[test]
    fn a_decision_of_the_user_waits() {
        let mut run = handed_over();
        let actions = ok(&mut run, end("solution", &choosing("One", false)));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        assert_eq!(held(&run), Some(&Hold::Decisions));
    }

    #[test]
    fn once_the_users_it_stays_the_users() {
        let mut run = handed_over();
        ok(&mut run, end("solution", &choosing("One", false)));
        ok(&mut run, sent_back());
        let actions = turn(&mut run, "solution", &choosing("Two", true));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(&run, "approval", NeedsYou, Some(Why::Approval));
        // Nor after a talk, a second click or a restart.
        turn(&mut run, "solution", &choosing("Three", true));
        let mut run = run.at_rest();
        for event in [Event::Restarted, Event::HandOver, Event::Tick] {
            assert_eq!(ok(&mut run, event), []);
            is(&run, "approval", NeedsYou, Some(Why::Approval));
        }
    }

    #[test]
    fn a_changed_solution_is_not_approved_by_an_old_check() {
        let mut run = checking();
        assert_eq!(turn(&mut run, "solution", &choosing("Two", true)), []);
        assert_eq!(ok(&mut run, accepted(1, 1)), [accept(2, 2)]);
        assert_eq!((&run.approved, &run.places[..]), (&None, &[][..]));
        // Nor does an answer to it count that comes again.
        ignored(&mut run, accepted(1, 1));
        ignored(&mut run, accepted(2, 1));
        ok(&mut run, accepted(2, 2));
        assert_eq!(run.approved.unwrap().text, "Two");

        // What an old check has found is not held against the new one.
        let mut run = checking();
        turn(&mut run, "solution", &choosing("Two", true));
        let not = Event::NotAccepted {
            version: 1,
            check: 1,
            hold: Hold::Questions,
        };
        assert_eq!(ok(&mut run, not), [accept(2, 2)]);
        assert_eq!(held(&run), None);
    }

    #[test]
    fn nothing_is_accepted_while_the_user_talks_to_the_architect() {
        let mut run = checking();
        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, accepted(1, 1)), []);
        assert_eq!(run.approved, None);
        let actions = ok(&mut run, end("solution", &choosing("Two", true)));
        assert_eq!(actions, [accept(2, 2)]);
    }

    #[test]
    fn a_solution_the_user_has_discussed_is_theirs() {
        let theirs = |run: &Run, actions: Vec<Action>| {
            assert_eq!(actions, [notify(News::Approval, "approval")]);
            is(run, "approval", NeedsYou, Some(Why::Approval));
            assert_eq!(held(run), Some(&Hold::Discussed));
        };
        let same = choosing("One", true);

        // In a paused run, where nothing tells that the Architect has asked.
        let mut run = handed_over();
        ok(&mut run, Event::Pause);
        ok(&mut run, end("solution", &same));
        assert_eq!(turn(&mut run, "solution", QUESTION), []);
        let actions = ok(&mut run, Event::Continue);
        theirs(&run, actions);

        // While jirmux checks: no answer, or the same solution again.
        let mut run = checking();
        let actions = turn(&mut run, "solution", &same);
        theirs(&run, actions);
        let mut run = checking();
        ok(&mut run, started("solution"));
        let actions = ok(&mut run, stopped("solution"));
        theirs(&run, actions);

        // Before the hand-over, by a message or Send back.
        let before = || {
            let mut run = new_run();
            begin(&mut run, "solution");
            turn(&mut run, "solution", &same);
            run
        };
        let mut run = before();
        turn(&mut run, "solution", QUESTION);
        let actions = ok(&mut run, Event::HandOver);
        theirs(&run, actions);
        let mut run = before();
        ok(&mut run, sent_back());
        turn(&mut run, "solution", &same);
        let actions = ok(&mut run, Event::HandOver);
        theirs(&run, actions);

        // A remark sent while the solution was written, and answered in the turn
        // that joined that one: both end at once.
        let both = |second: &str| {
            Event::TurnEnded(TurnEnd {
                answers: vec![read_by(&same, &[]), read_by(second, &["the user's"])],
                ..TurnEnd::saying("solution", "")
            })
        };
        for second in [QUESTION, &same] {
            let mut run = handed_over();
            let actions = ok(&mut run, both(second));
            theirs(&run, actions);
        }
        let mut run = handed_over();
        let actions = ok(&mut run, both(&choosing("Two", true)));
        assert_eq!(actions, [accept(1, 1)]);

        // While the Architect works on it anew, and brings the same.
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &same);
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        turn(&mut run, "solution", QUESTION);
        is(&run, "solution", NeedsYou, Some(Why::Question));
        turn(&mut run, "solution", &same);
        let actions = ok(&mut run, Event::HandOver);
        theirs(&run, actions);

        // Also when the remark joined the turn that a letter of jirmux began.
        for apart in [false, true] {
            let mut run = before();
            ok(&mut run, Event::AnalysisRedone { at: 50 });
            ok(&mut run, started("solution"));
            let letter = run.steps["solution"].live.letters[0].clone();
            let answers = if apart {
                let first = read_by(QUESTION, &[&letter.id]);
                vec![first, read_by(&same, &["the user's"])]
            } else {
                vec![read_by(&same, &[&letter.id, "the user's"])]
            };
            let end = TurnEnd {
                turn: letter.turn,
                answers,
                ..TurnEnd::saying("solution", "")
            };
            ok(&mut run, Event::TurnEnded(end));
            is(&run, "solution", Done, None);
            let actions = ok(&mut run, Event::HandOver);
            theirs(&run, actions);
        }

        // And when the user then stops the pipeline.
        let mut run = before();
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        ok(&mut run, started("solution"));
        let letter = run.steps["solution"].live.letters[0].clone();
        ok(&mut run, Event::Stop);
        stops(&mut run, "solution", letter.turn);
        let end = TurnEnd {
            turn: letter.turn,
            answers: vec![read_by("", &[&letter.id, "the user's"])],
            stopped: true,
            ..TurnEnd::saying("solution", "")
        };
        ok(&mut run, Event::TurnEnded(end));
        ok(&mut run, Event::Continue);
        turn(&mut run, "solution", &same);
        let actions = ok(&mut run, Event::HandOver);
        theirs(&run, actions);

        // While a command of the Architect still runs in the background.
        let mut run = handed_over();
        ok(&mut run, Event::Pause);
        let beside = TurnEnd {
            background: true,
            ..TurnEnd::saying("solution", &same)
        };
        ok(&mut run, Event::TurnEnded(beside));
        turn(&mut run, "solution", QUESTION);
        let actions = ok(&mut run, Event::Continue);
        theirs(&run, actions);

        // Another one is for the rule.
        let mut run = before();
        turn(&mut run, "solution", QUESTION);
        turn(&mut run, "solution", &choosing("Two", true));
        assert_eq!(ok(&mut run, Event::HandOver), [accept(2, 1)]);
    }

    #[test]
    fn an_older_solution_that_was_discussed_is_not_listed_anew() {
        let mut run = at_approval();
        let step = run.steps.get_mut("solution").unwrap();
        if let Some(StepResult::Solution(solution)) = &mut step.result {
            solution.decisions = None;
        }
        turn(&mut run, "solution", QUESTION);
        let actions = ok(&mut run, Event::HandOver);
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        is(&run, "solution", Done, None);
    }

    #[test]
    fn a_choice_of_the_user_stays_theirs_when_it_is_recommended() {
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &choosing("One", true));
        let event = Event::Approved {
            version: 1,
            places: vec![place("api")],
            picks: vec![Pick {
                decision: 1,
                option: 2,
            }],
        };
        ok(&mut run, event);
        begin_told(&mut run, "code");
        let there = choosing("Two", true).replace("\"recommended\": 1", "\"recommended\": 2");
        turn(&mut run, "solution", &there);
        ok(&mut run, approved(2));
        assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
    }

    #[test]
    fn what_the_check_finds_is_the_users() {
        let mut run = checking();
        let hold = Hold::Worktree {
            repo: Some("api".into()),
            message: "there".into(),
        };
        let not = Event::NotAccepted {
            version: 1,
            check: 1,
            hold: hold.clone(),
        };
        assert_eq!(ok(&mut run, not), [notify(News::Approval, "approval")]);
        assert_eq!(held(&run), Some(&hold));
        let event = Event::Approved {
            version: 1,
            places: vec![place("api")],
            picks: Vec::new(),
        };
        ok(&mut run, event);
        is(&run, "approval", Done, None);
    }

    #[test]
    fn a_task_changed_since_the_hand_over_waits() {
        // Before the first solution.
        let mut run = handed_over();
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        let actions = ok(&mut run, end("solution", &choosing("One", true)));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        assert_eq!(held(&run), Some(&Hold::TaskChanged));

        // While jirmux checks: the solution is of the older text.
        let mut run = checking();
        ok(&mut run, Event::AnalysisRedone { at: 50 });
        assert_eq!(ok(&mut run, accepted(1, 1)), []);
        assert_eq!(run.approved, None);
        let actions = turn(&mut run, "solution", &choosing("Two", true));
        assert_eq!(actions, [notify(News::Approval, "approval")]);
        assert_eq!(held(&run), Some(&Hold::TaskChanged));
    }

    #[test]
    fn a_pause_puts_the_check_off() {
        let mut run = handed_over();
        ok(&mut run, Event::Pause);
        assert_eq!(ok(&mut run, end("solution", &choosing("One", true))), []);
        is(&run, "approval", Waiting, None);
        assert_eq!(run.waits_for("approval"), Some(WaitsFor::Continue));
        assert_eq!(ok(&mut run, Event::Continue), [accept(1, 1)]);
        // In the middle of it too.
        ok(&mut run, Event::Pause);
        assert_eq!(ok(&mut run, accepted(1, 1)), []);
        assert_eq!((&run.approved, held(&run)), (&None, None));
        assert_eq!(ok(&mut run, Event::Continue), [accept(1, 2)]);

        let mut run = run.at_rest();
        assert_eq!(ok(&mut run, Event::Restarted), [accept(1, 3)]);

        let mut run = handed_over();
        run.issue.status_category = "done".into();
        assert_eq!(ok(&mut run, end("solution", &choosing("One", true))), []);
        assert_eq!(run.waits_for("approval"), Some(WaitsFor::TaskDone));
    }

    #[test]
    fn handing_over_twice_is_harmless() {
        let mut run = checking();
        ignored(&mut run, Event::HandOver);
        let mut run = handed_over();
        ignored(&mut run, Event::HandOver);
    }

    #[test]
    fn not_once_approved() {
        refused(&mut in_code(), Event::HandOver);
        let mut run = checking();
        ok(&mut run, accepted(1, 1));
        refused(&mut run, Event::HandOver);
    }

    #[test]
    fn handing_over_continues() {
        // The solution waits for the user, in a paused run.
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &choosing("One", true));
        ok(&mut run, Event::Pause);
        assert_eq!(ok(&mut run, Event::HandOver), [accept(1, 1)]);
        assert!(!run.paused);
        let handed = run.factory.unwrap();
        assert_eq!((handed.at, handed.analysis_at), (100, 5));

        // Also one that was handed over before.
        let mut run = handed_over();
        ok(&mut run, Event::Stop);
        ok(&mut run, stopped("solution"));
        assert_eq!(run.startable(), [""; 0]);
        ok(&mut run, Event::HandOver);
        assert_eq!(run.startable(), ["solution"]);
    }

    #[test]
    fn the_users_approval_hands_over() {
        let mut run = at_approval();
        ok(&mut run, Event::Pause);
        assert!(!run.counts_for_user());
        ok(&mut run, approved(1));
        let handed = run.factory.clone().unwrap();
        assert_eq!((handed.at, handed.analysis_at), (100, 5));
        assert!(handed.fixes && handed.hold.is_none() && !run.paused);
        assert_eq!(run.startable(), ["code"]);

        // One handed over before there was a loop has it from now on, and what
        // held its solution stays known.
        let mut run = handed_over();
        run.factory.as_mut().unwrap().fixes = false;
        turn(&mut run, "solution", &choosing("One", false));
        ok(&mut run, Event::Pause);
        ok(&mut run, approved(1));
        let handed = run.factory.as_ref().unwrap();
        assert!(handed.fixes && handed.hold.is_some() && run.paused);
    }

    #[test]
    fn an_older_run_is_not_handed_over_by_an_offer() {
        let mut run = in_code();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, approved(2));
        assert_eq!(run.solution_version, 2);
        assert_eq!((run.offered.is_some(), run.factory), (false, None));
    }

    #[test]
    fn an_older_solution_is_asked_for_its_decisions() {
        let mut run = at_approval();
        let step = run.steps.get_mut("solution").unwrap();
        let Some(StepResult::Solution(solution)) = &mut step.result else {
            unreachable!();
        };
        solution.decisions = None;
        let actions = ok(&mut run, Event::HandOver);
        says(&actions, "solution", &["`decisions`", "`reversible`"]);
        is(&run, "solution", Working, None);
        // The one from before it was asked is not taken.
        let actions = turn(&mut run, "solution", &proposal("One"));
        assert_eq!(actions, [accept(2, 1)]);

        // It says no more than that: the user has to look.
        let mut run = at_approval();
        let step = run.steps.get_mut("solution").unwrap();
        if let Some(StepResult::Solution(solution)) = &mut step.result {
            solution.decisions = None;
        }
        ok(&mut run, Event::HandOver);
        turn(&mut run, "solution", QUESTION);
        is(&run, "solution", NeedsYou, Some(Why::Question));
        // The task has changed since: then all is asked for anew.
        let actions = ok(&mut run, Event::AnalysisRedone { at: 50 });
        assert_eq!(actions, [send("solution", prompts::analysis_redone(false))]);
    }

    #[test]
    fn a_changed_decision_reaches_the_implementer() {
        let mut run = checking();
        refused(&mut run, change(1, 1, 2));
        ok(&mut run, accepted(1, 1));
        begin_told(&mut run, "code");
        for wrong in [
            change(1, 1, 1),
            change(0, 1, 2),
            change(1, 2, 1),
            change(1, 1, 3),
        ] {
            refused(&mut run, wrong);
        }
        let actions = ok(&mut run, change(1, 1, 2));
        says(&actions, "code", &["a decision in it", "Where?: there"]);
        assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
        // Back to what was recommended is the user's too.
        let actions = ok(&mut run, change(1, 1, 1));
        says(&actions, "code", &["Where?: here"]);
        assert!(run.choices[0].by_user);

        turn(&mut run, "code", CODE);
        clean(&mut run, "code");
        assert!(run.is_ready());
        ok(&mut run, change(1, 1, 2));
        assert!(!run.is_ready());
        is(&run, "code", Working, None);

        // First the offer.
        turn(&mut run, "solution", &choosing("Two", true));
        refused(&mut run, change(2, 1, 1));
        ok(&mut run, Event::OfferDropped);
        ok(&mut run, change(2, 1, 1));
    }

    #[test]
    fn the_approval_needs_every_decision() {
        let open = choosing("One", false).replace("\"recommended\": 1,", "");
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &open);
        refused(&mut run, approved(1));
        let event = |option| Event::Approved {
            version: 1,
            places: vec![place("api")],
            picks: vec![Pick {
                decision: 1,
                option,
            }],
        };
        refused(&mut run, event(3));
        ok(&mut run, event(2));
        assert_eq!((run.choices[0].option, run.choices[0].by_user), (2, true));
    }

    #[test]
    fn leaving_the_board_is_not_the_users_pause() {
        let mut run = handed_over();
        ok(&mut run, Event::LeftBoard);
        assert!(run.paused && run.left_board);
        for event in [Event::Pause, Event::Continue, Event::Stop, Event::HandOver] {
            let mut run = run.clone();
            ok(&mut run, event);
            assert!(!run.left_board);
        }
        ok(&mut run, Event::Pause);
        ok(&mut run, Event::LeftBoard);
        assert!(run.paused && !run.left_board);
    }

    #[test]
    fn a_step_knows_since_when_it_stands_so() {
        let mut run = at_approval();
        assert_eq!(run.steps["approval"].since, Some(100));
        run.apply(Event::Tick, 200).unwrap();
        assert_eq!(run.steps["approval"].since, Some(100));
        run.apply(Event::AnalysisRedone { at: 50 }, 300).unwrap();
        is(&run, "approval", Waiting, None);
        assert_eq!(run.steps["approval"].since, Some(300));
    }

    #[test]
    fn ready_again_is_not_filed() {
        let mut run = in_code();
        refused(&mut run, Event::File);
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        assert_eq!(run.filed, Some(false));
        ok(&mut run, Event::File);
        assert_eq!(run.filed, Some(true));
        turn(&mut run, "code", "Done.");
        clean(&mut run, "code");
        assert!(run.is_ready());
        assert_eq!(run.filed, Some(false));
    }

    #[test]
    fn a_run_of_0_10_0_loads() {
        let mut run = at_approval();
        let mut old = serde_json::to_value(&run).unwrap();
        let fields = old.as_object_mut().unwrap();
        for new in ["factory", "choices", "discussed", "left_board", "filed"] {
            assert!(fields.remove(new).is_some(), "{new}");
        }
        let result = &mut old["steps"]["solution"]["result"];
        assert!(
            result
                .as_object_mut()
                .unwrap()
                .remove("decisions")
                .is_some()
        );
        let mut loaded: Run = serde_json::from_value(old).unwrap();
        assert_eq!((&loaded.factory, loaded.filed), (&None, None));
        // Its open approval still works.
        ok(&mut loaded, Event::Restarted);
        ok(&mut loaded, approved(1));
        is(&loaded, "approval", Done, None);
        ok(&mut run, approved(1));
        assert_eq!(run.choices, []);
    }

    mod checks;
    mod fixing;
}
