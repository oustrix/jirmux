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
mod tests;
