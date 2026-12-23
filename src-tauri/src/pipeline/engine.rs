//! The pipeline of one task: what happened goes in, what to do comes out. Pure:
//! no clock, no files, no locks, so that every rule can be tested by itself.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::agents::{Access, Agent};
use super::prompts::{self, PlaceNote};
use super::result::{Block, Solution, StepResult, WantedRepo, read_block};
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme};
use crate::chat::manager::{ChatError, TurnEnd};
use crate::jira::Issue;

/// How often a bad result block, or uncommitted changes, are sent back.
const SEND_BACK: u8 = 2;
/// How long to wait for a limit that does not say when it resets.
const LIMIT_WAIT: i64 = 1800;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PipeState {
    #[default]
    Waiting,
    Working,
    NeedsYou,
    Interrupted,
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
    /// No step has it: `Run.offered` stands beside them.
    NewSolution,
    Restarted,
    Limit {
        #[ts(type = "number")]
        until: i64,
    },
}

/// What a step's chat has to be told once its turn comes.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Owed {
    GoOn,
    Analysis,
    Solution,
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
    pub silent: bool,

    // Only for the engine. A `run.json` of an earlier version may lack any.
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
    /// Since when the chat's turn runs.
    #[serde(default)]
    #[ts(skip)]
    pub turn_since: Option<i64>,
    /// jirmux sent a message, and no turn was reported since.
    #[serde(default)]
    #[ts(skip)]
    pub sent: bool,
    /// A turn began in this chat, so it knows its task.
    #[serde(default)]
    #[ts(skip)]
    pub briefed: bool,
    /// jirmux stopped the turn that runs or is about to: its end says nothing,
    /// and until it has come a message would be given back unread.
    #[serde(default)]
    #[ts(skip)]
    pub cut: bool,
    /// The last question whether everything is committed, and whether its
    /// answer is still awaited.
    #[serde(default)]
    #[ts(skip)]
    pub check: u32,
    #[serde(default)]
    #[ts(skip)]
    pub checking: bool,
    /// The user wrote after the step was done: its turns need no block.
    #[serde(default)]
    #[ts(skip)]
    pub reopened: bool,
    #[serde(default)]
    #[ts(skip)]
    pub owed: Option<Owed>,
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
    /// Grows with every new solution.
    pub solution_version: u32,
    pub approved: Option<Solution>,
    /// A later solution, which changes nothing until it is approved.
    pub offered: Option<Solution>,
    pub places: Vec<Place>,
    /// The task was analysed again after the approval.
    pub task_changed: bool,
    /// The user has looked at it since it became ready.
    pub seen: bool,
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
    TurnStarted {
        chat: String,
    },
    TurnEnded(TurnEnd),
    ChatGone {
        chat: String,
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
    },
    /// Whether everything is committed could not be found out.
    CheckFailed {
        step: String,
        check: u32,
        message: String,
    },
    Approved {
        version: u32,
        places: Vec<Place>,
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
    Pause,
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Send { chat: String, text: String },
    StopChat { chat: String },
    CheckClean { step: String, check: u32 },
    Notify(News),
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

impl StepRun {
    fn set(&mut self, state: PipeState, why: Option<Why>) {
        self.state = state;
        self.why = why;
        self.checking = false;
        if state != PipeState::Done {
            self.finished_at = None;
        }
    }

    fn finish(&mut self, now: i64) {
        self.set(PipeState::Done, None);
        self.finished_at = Some(now);
        self.reopened = false;
        self.start_counting_again();
    }

    fn start_counting_again(&mut self) {
        self.bad_blocks = 0;
        self.dirty = 0;
        self.retried = false;
    }

    fn close_turn(&mut self, now: i64) {
        if let Some(since) = self.turn_since.take() {
            self.worked += (now - since).max(0);
        }
        self.sent = false;
        self.silent = false;
    }

    /// Stops the chat; the step's state is the caller's.
    fn stop(&mut self, actions: &mut Vec<Action>) {
        if let Some(chat) = &self.chat {
            actions.push(Action::StopChat { chat: chat.clone() });
            self.cut |= self.sent || self.turn_since.is_some();
        }
    }

    fn message(&mut self, text: String, actions: &mut Vec<Action>) {
        if let Some(chat) = &self.chat {
            actions.push(Action::Send {
                chat: chat.clone(),
                text,
            });
            self.sent = true;
        }
    }

    /// Sends a message that the step works on from now.
    fn work_on(&mut self, text: String, actions: &mut Vec<Action>) {
        self.set(PipeState::Working, None);
        self.message(text, actions);
    }

    fn need(&mut self, why: Why, actions: &mut Vec<Action>) {
        self.set(PipeState::NeedsYou, Some(why));
        actions.push(Action::Notify(News::NeedsYou));
    }

    fn awaits(&self, check: u32) -> bool {
        self.checking && self.check == check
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
            places: Vec::new(),
            task_changed: false,
            seen: false,
        }
    }

    /// An event that came too late, or is about a chat of nobody here, changes
    /// nothing. An error is for who asked, and changes nothing either.
    pub fn apply(&mut self, event: Event, now: i64) -> Result<Vec<Action>, String> {
        let mut next = self.clone();
        let mut actions = Vec::new();
        next.handle(event, now, &mut actions)?;
        next.settle(now, &mut actions);
        *self = next;
        Ok(actions)
    }

    /// Agent steps to start; none while paused.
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

    pub fn place_notes(&self) -> Vec<PlaceNote> {
        notes(&self.places)
    }

    fn is(&self, id: &str, state: PipeState) -> bool {
        self.steps.get(id).is_some_and(|s| s.state == state)
    }

    fn can_start(&self, step: &PipeStep) -> bool {
        !self.paused
            && matches!(step.kind, PipeKind::Agent { .. })
            && self
                .steps
                .get(&step.id)
                .is_some_and(|s| s.state == PipeState::Waiting && s.owed.is_none() && !s.cut)
            && self.led_to(&step.id)
    }

    /// Everything before the step is done: not only its `after`, as a step
    /// further back may have been opened again.
    fn led_to(&self, id: &str) -> bool {
        self.scheme
            .ancestors(id)
            .iter()
            .all(|id| self.is(id, PipeState::Done))
    }

    fn edits(&self, id: &str) -> bool {
        self.scheme.access_of(id, &self.agents) == Some(Access::Edit)
    }

    fn result_kind(&self, id: &str) -> Option<ResultKind> {
        match self.scheme.step(id)?.kind {
            PipeKind::Agent { result, .. } => Some(result),
            _ => None,
        }
    }

    /// The scheme has at most one step of either kind.
    fn solution_step(&self) -> Option<String> {
        let mut steps = self.scheme.steps.iter();
        steps
            .find(|s| self.result_kind(&s.id) == Some(ResultKind::Solution))
            .map(|s| s.id.clone())
    }

    /// The approval, when it waits for the user.
    fn open_approval(&self) -> Option<String> {
        let mut steps = self.scheme.steps.iter();
        steps
            .find(|s| s.kind == PipeKind::Approval && self.is(&s.id, PipeState::NeedsYou))
            .map(|s| s.id.clone())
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
                if !self.scheme.step(&step).is_some_and(|s| self.can_start(s)) {
                    return Err(format!("The step `{step}` cannot start now"));
                }
                let s = self.step_mut(&step)?;
                s.chat = Some(chat);
                s.started_at.get_or_insert(now);
                s.set(PipeState::Working, None);
                // The first message follows.
                s.sent = true;
            }
            Event::StartFailed { step, message } => {
                if self.scheme.step(&step).is_some_and(|s| self.can_start(s)) {
                    self.step_mut(&step)?.need(Why::Failed { message }, actions);
                }
            }
            Event::TurnStarted { chat } => self.turn_started(&chat, now, actions),
            Event::TurnEnded(end) => self.turn_ended(end, now, actions),
            Event::ChatGone { chat } => self.chat_gone(&chat, now),
            Event::Clean { step, check } => {
                let s = self.step_mut(&step)?;
                if s.awaits(check) {
                    s.finish(now);
                }
            }
            Event::Dirty { step, check, repos } => {
                let s = self.step_mut(&step)?;
                if !s.awaits(check) {
                    return Ok(());
                }
                if s.dirty < SEND_BACK {
                    s.dirty += 1;
                    s.work_on(prompts::uncommitted(&repos), actions);
                } else {
                    let message = format!("There are uncommitted changes in: {}", repos.join(", "));
                    s.need(Why::Failed { message }, actions);
                }
            }
            Event::CheckFailed {
                step,
                check,
                message,
            } => {
                let s = self.step_mut(&step)?;
                if s.awaits(check) {
                    s.need(Why::Failed { message }, actions);
                }
            }
            Event::Approved { version, places } => self.approve(version, places, now, actions)?,
            Event::SentBack { comment } => {
                if comment.trim().is_empty() {
                    return Err("Say what should be different".into());
                }
                let solution = self
                    .open_approval()
                    .and_then(|_| self.solution_step())
                    .ok_or("No solution waits for an approval")?;
                let s = self.step_mut(&solution)?;
                s.start_counting_again();
                s.work_on(prompts::sent_back(&comment), actions);
            }
            Event::ReposAdded { step, places } => {
                self.asked_for_repos(&step)?;
                let text = prompts::repos_added(&notes(&places));
                self.add_places(places);
                self.step_mut(&step)?.work_on(text, actions);
            }
            Event::ReposRefused { step, comment } => {
                let s = self.asked_for_repos(&step)?;
                s.work_on(prompts::repos_refused(&comment), actions);
            }
            Event::OfferDropped => {
                self.offered.take().ok_or("No new solution is offered")?;
            }
            Event::Pause => self.paused = true,
            Event::Continue => {
                self.paused = false;
                for id in self.ids(|s| s.state == PipeState::Interrupted) {
                    self.step_mut(&id)?.start_counting_again();
                    self.resume(&id, actions);
                }
            }
            Event::Stop => {
                self.paused = true;
                for id in self.ids(|s| s.state == PipeState::Working) {
                    let s = self.step_mut(&id)?;
                    s.stop(actions);
                    s.set(PipeState::Interrupted, Some(Why::Stopped));
                }
            }
            Event::Retry { step } => self.retry(&step, actions)?,
            Event::Tick => {
                if !self.paused {
                    let over =
                        |s: &StepRun| matches!(s.why, Some(Why::Limit { until }) if until <= now);
                    for id in self.ids(over) {
                        self.resume(&id, actions);
                    }
                }
            }
            Event::Restarted => self.restarted(actions),
            Event::AnalysisRedone { at } => self.analysis_redone(at, actions),
            Event::Silent { step } => {
                let s = self.step_mut(&step)?;
                if s.state == PipeState::Working && s.turn_since.is_some() && !s.silent {
                    s.silent = true;
                    actions.push(Action::Notify(News::Silent));
                }
            }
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
        if !self.paused {
            for id in self.ids(|s| s.state == PipeState::Waiting && s.owed.is_some()) {
                if self.led_to(&id) {
                    self.resume(&id, actions);
                }
            }
        }
        for step in self.scheme.steps.clone() {
            let led_to = self.led_to(&step.id);
            let Some(s) = self.steps.get_mut(&step.id) else {
                continue;
            };
            match (&step.kind, s.state) {
                (PipeKind::Approval, PipeState::Waiting) if led_to => {
                    s.started_at.get_or_insert(now);
                    s.set(PipeState::NeedsYou, Some(Why::Approval));
                    actions.push(Action::Notify(News::Approval));
                }
                (PipeKind::Approval, PipeState::NeedsYou) if !led_to => {
                    s.set(PipeState::Waiting, None);
                }
                (PipeKind::Ready, PipeState::Waiting) if led_to => {
                    s.started_at.get_or_insert(now);
                    s.finish(now);
                    self.seen = false;
                    actions.push(Action::Notify(News::Ready));
                }
                (PipeKind::Ready, PipeState::Done) if !led_to => {
                    s.set(PipeState::Waiting, None);
                }
                _ => {}
            }
        }
    }

    /// Lets a step that stood go on, as soon as it may.
    fn resume(&mut self, id: &str, actions: &mut Vec<Action>) {
        let led_to = self.led_to(id);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if !led_to {
            // A step before it was opened again.
            s.set(PipeState::Waiting, None);
            s.owed.get_or_insert(Owed::GoOn);
        } else if s.cut {
            // `turn_ended` calls again.
            s.set(PipeState::Working, None);
        } else if !s.briefed {
            // Started anew, in the same chat: the first message says it all.
            s.set(PipeState::Waiting, None);
            s.owed = None;
        } else {
            self.tell(id, actions);
        }
    }

    /// Sends what the step's chat is owed, or else tells it to go on.
    fn tell(&mut self, id: &str, actions: &mut Vec<Action>) {
        let places = self.place_notes();
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let text = match (s.owed.take(), &self.approved) {
            (Some(Owed::Analysis), _) => prompts::analysis_redone(),
            (Some(Owed::Solution), Some(solution)) => prompts::new_solution(solution, &places),
            _ => prompts::go_on(),
        };
        s.work_on(text, actions);
    }

    fn turn_started(&mut self, chat: &str, now: i64, actions: &mut Vec<Action>) {
        let Some((id, _)) = self.step_of(chat) else {
            return;
        };
        let (edits, led_to) = (self.edits(&id), self.led_to(&id));
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        s.turn_since.get_or_insert(now);
        s.briefed = true;
        s.sent = false;
        // What was found before this turn no longer holds.
        s.checking = false;
        if s.cut {
            return;
        }
        match s.state {
            PipeState::Working => return,
            // It has nothing to do yet, or a step before it works again.
            PipeState::Waiting if s.owed.is_none() || !led_to => return,
            PipeState::Done if !edits => {
                // A discussion: the result stays.
                s.start_counting_again();
                return;
            }
            PipeState::Done => s.reopened = true,
            _ => {}
        }
        s.start_counting_again();
        s.set(PipeState::Working, None);
        match s.owed {
            // The user has told it already.
            Some(Owed::GoOn) => s.owed = None,
            Some(_) => self.tell(&id, actions),
            None => {}
        }
    }

    fn turn_ended(&mut self, end: TurnEnd, now: i64, actions: &mut Vec<Action>) {
        let Some((id, s)) = self.step_of(&end.chat) else {
            return;
        };
        s.close_turn(now);
        s.tokens += end.tokens;
        if std::mem::take(&mut s.cut) {
            // Continue was faster than the end.
            if s.state == PipeState::Working {
                self.resume(&id, actions);
            }
            return;
        }
        match s.state {
            PipeState::Working if s.checking => {}
            PipeState::Working if end.stopped => s.set(PipeState::NeedsYou, Some(Why::Stopped)),
            PipeState::Working => match end.error {
                Some(e) => self.failed(&id, e, now, actions),
                None => self.answered(&id, &end.text, now, actions),
            },
            PipeState::Done if !end.stopped && end.error.is_none() => {
                self.discussed(&id, &end.text, actions);
            }
            _ => {}
        }
    }

    fn failed(&mut self, id: &str, e: ChatError, now: i64, actions: &mut Vec<Action>) {
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        match e.code.as_str() {
            "gone" => s.set(PipeState::NeedsYou, Some(Why::ChatDeleted)),
            "limit" => {
                // A time already past would be tried at once, again and again.
                let until = e.resets_at.filter(|&at| at > now);
                let until = until.unwrap_or(now + LIMIT_WAIT);
                s.set(PipeState::Interrupted, Some(Why::Limit { until }));
            }
            "died" | "error" if !s.retried => {
                s.retried = true;
                self.resume(id, actions);
            }
            _ => {
                // Claude never got to work, so it may not know its task.
                s.briefed &= s.tokens > 0;
                s.need(Why::Failed { message: e.message }, actions);
            }
        }
    }

    /// A turn of a working step ended well.
    fn answered(&mut self, id: &str, text: &str, now: i64, actions: &mut Vec<Action>) {
        let (edits, Some(kind)) = (self.edits(id), self.result_kind(id)) else {
            return;
        };
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        match read_block(text, kind) {
            Block::None if s.reopened => {}
            Block::None => return s.need(Why::Question, actions),
            Block::Bad(e) if s.bad_blocks < SEND_BACK => {
                s.bad_blocks += 1;
                return s.work_on(prompts::bad_block(&e), actions);
            }
            Block::Bad(_) => return s.need(Why::NoBlock, actions),
            Block::NeedsRepos(repos) => {
                // More than a remark of the user's: it has to report again.
                s.reopened = false;
                return s.need(Why::Repos { repos }, actions);
            }
            Block::Result(result) => {
                s.bad_blocks = 0;
                self.take_result(id, result, actions);
            }
        }
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if edits {
            s.check += 1;
            s.checking = true;
            actions.push(Action::CheckClean {
                step: id.to_string(),
                check: s.check,
            });
        } else {
            s.finish(now);
        }
    }

    /// A turn in the chat of a step that stays done.
    fn discussed(&mut self, id: &str, text: &str, actions: &mut Vec<Action>) {
        // One that changes files does not stay done: this end came alone.
        if self.edits(id) {
            return;
        }
        let (Some(kind), Some(s)) = (self.result_kind(id), self.steps.get_mut(id)) else {
            return;
        };
        match read_block(text, kind) {
            Block::Bad(e) if s.bad_blocks < SEND_BACK => {
                s.bad_blocks += 1;
                s.message(prompts::bad_block(&e), actions);
            }
            Block::Result(result) => {
                s.bad_blocks = 0;
                self.take_result(id, result, actions);
            }
            _ => {}
        }
    }

    fn take_result(&mut self, id: &str, result: StepResult, actions: &mut Vec<Action>) {
        let open = self.open_approval().is_some();
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        // The same solution said again is not a new one to approve.
        let same = s.result.as_ref() == Some(&result);
        s.result = Some(result.clone());
        let StepResult::Solution(solution) = result else {
            return;
        };
        if same {
            return;
        }
        self.solution_version += 1;
        if self.approved.is_some() {
            // Back to the approved one: nothing is left to offer.
            self.offered = Some(solution).filter(|s| self.approved.as_ref() != Some(s));
            if self.offered.is_some() {
                actions.push(Action::Notify(News::NeedsYou));
            }
        } else if open {
            actions.push(Action::Notify(News::Approval));
        }
    }

    fn chat_gone(&mut self, chat: &str, now: i64) {
        let Some((_, s)) = self.step_of(chat) else {
            return;
        };
        s.close_turn(now);
        s.cut = false;
        if s.state != PipeState::Done {
            s.set(PipeState::NeedsYou, Some(Why::ChatDeleted));
        }
    }

    fn approve(
        &mut self,
        version: u32,
        places: Vec<Place>,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let approval = self.open_approval();
        if approval.is_none() && self.offered.is_none() {
            return Err("No solution waits for an approval".into());
        }
        if version != self.solution_version {
            return Err("The solution has changed: look at the new one".into());
        }
        if let Some(approval) = approval {
            let result = self
                .solution_step()
                .and_then(|id| self.steps.get(&id)?.result.clone());
            let Some(StepResult::Solution(solution)) = result else {
                return Err("There is no solution to approve".into());
            };
            self.approved = Some(solution);
            self.add_places(places);
            self.step_mut(&approval)?.finish(now);
            return Ok(());
        }
        self.approved = self.offered.take();
        self.add_places(places);
        self.replace_solution(actions);
        Ok(())
    }

    /// Every step that has begun to change files starts from the new solution.
    /// Two may not do so at once, so a later one waits for those before it,
    /// even when that stops its work.
    fn replace_solution(&mut self, actions: &mut Vec<Action>) {
        let begun = self.ids(|s| s.chat.is_some());
        let begun: Vec<_> = begun.into_iter().filter(|id| self.edits(id)).collect();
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
            s.owed = Some(Owed::Solution);
            match (s.state, &s.why) {
                // Told once the stopped turn has ended.
                (PipeState::Working, _) if first && s.cut => {}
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

    /// The step, about to go on with the user's answer.
    fn asked_for_repos(&mut self, id: &str) -> Result<&mut StepRun, String> {
        let s = self.step_mut(id)?;
        if !matches!(s.why, Some(Why::Repos { .. })) {
            return Err(format!("The step `{id}` does not ask for a repository"));
        }
        s.start_counting_again();
        Ok(s)
    }

    fn retry(&mut self, id: &str, actions: &mut Vec<Action>) -> Result<(), String> {
        let s = self.step_mut(id)?;
        match (s.state, &s.why) {
            (PipeState::NeedsYou, Some(Why::Repos { .. })) => {
                return Err(format!("The step `{id}` waits for a repository"));
            }
            (PipeState::NeedsYou, Some(Why::Approval)) => {
                return Err(format!("The step `{id}` waits for an approval"));
            }
            (PipeState::NeedsYou | PipeState::Interrupted, _) => {}
            _ => return Err(format!("The step `{id}` has nothing to try again")),
        }
        s.start_counting_again();
        if s.chat.is_none() || s.why == Some(Why::ChatDeleted) {
            s.chat = None;
            s.briefed = false;
            s.reopened = false;
            s.owed = None;
            s.set(PipeState::Waiting, None);
        } else {
            self.resume(id, actions);
        }
        Ok(())
    }

    /// No turn has outlived jirmux, and no answer is on its way.
    fn restarted(&mut self, actions: &mut Vec<Action>) {
        for s in self.steps.values_mut() {
            s.turn_since = None;
            s.sent = false;
            s.cut = false;
            s.silent = false;
        }
        for id in self.ids(|s| s.state == PipeState::Working) {
            if self.edits(&id) || self.paused {
                if let Some(s) = self.steps.get_mut(&id) {
                    s.set(PipeState::Interrupted, Some(Why::Restarted));
                }
            } else {
                self.resume(&id, actions);
            }
        }
    }

    fn analysis_redone(&mut self, at: i64, actions: &mut Vec<Action>) {
        if at <= self.analysis_at {
            return;
        }
        let solution = self.solution_step().filter(|_| self.approved.is_none());
        let Some(id) = solution else {
            self.task_changed = true;
            return;
        };
        self.analysis_at = at;
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        if s.chat.is_none() || s.why == Some(Why::ChatDeleted) {
            // Its first message will name the new one.
            return;
        }
        s.start_counting_again();
        s.owed = Some(Owed::Analysis);
        match s.state {
            // Told once the stopped turn has ended.
            PipeState::Working if s.cut => {}
            PipeState::Working => self.tell(&id, actions),
            PipeState::Interrupted => {}
            // `settle` tells it, unless the run is paused.
            _ => s.set(PipeState::Waiting, None),
        }
    }
}

fn notes(places: &[Place]) -> Vec<PlaceNote> {
    places
        .iter()
        .map(|p| PlaceNote {
            repo: p.repo.clone(),
            path: p.path.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::pipeline::agents::AgentStore;
    use Action::{CheckClean, Notify, Send, StopChat};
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
            "```jirmux-result\n{{\"text\": \"{text}\", \"repos\": [{{\"name\": \"api\"}}]}}\n```"
        )
    }

    fn agents() -> Vec<Agent> {
        let tmp = tempfile::tempdir().unwrap();
        let store = AgentStore::new(tmp.path().to_path_buf());
        store.list().into_iter().map(|e| e.agent).collect()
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
        run_of(Scheme::default_scheme())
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
            },
        }
    }

    /// The default with more steps, `ready` after `last`.
    fn with(steps: Vec<PipeStep>, last: &[&str]) -> Run {
        let mut scheme = Scheme::default_scheme();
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
            chat: chat.into(),
            text: text.into(),
            error: None,
            stopped: false,
            tokens: 10,
        })
    }

    fn stopped(chat: &str) -> Event {
        Event::TurnEnded(TurnEnd {
            chat: chat.into(),
            text: String::new(),
            error: None,
            stopped: true,
            tokens: 0,
        })
    }

    fn fail(chat: &str, code: &str, resets_at: Option<i64>) -> Event {
        Event::TurnEnded(TurnEnd {
            chat: chat.into(),
            text: String::new(),
            error: Some(ChatError {
                resets_at,
                ..ChatError::new(code, format!("it {code}"))
            }),
            stopped: false,
            tokens: 0,
        })
    }

    fn started(chat: &str) -> Event {
        Event::TurnStarted { chat: chat.into() }
    }

    fn place(repo: &str) -> Place {
        Place {
            repo: repo.into(),
            path: format!("/w/K-1/{repo}").into(),
            start: "abc".into(),
        }
    }

    fn ok(run: &mut Run, event: Event) -> Vec<Action> {
        run.apply(event, 100).unwrap()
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
        }
    }

    fn approve_first(run: &mut Run) {
        begin(run, "solution");
        turn(run, "solution", &proposal("One"));
        ok(run, approved(1));
        begin(run, "code");
        ok(run, started("code"));
    }

    fn at_approval() -> Run {
        let mut run = new_run();
        begin(&mut run, "solution");
        turn(&mut run, "solution", &proposal("One"));
        run
    }

    /// In the first turn of the Implementer.
    fn in_code() -> Run {
        let mut run = new_run();
        approve_first(&mut run);
        run
    }

    fn check_of(run: &Run, step: &str) -> u32 {
        assert!(run.steps[step].checking);
        run.steps[step].check
    }

    fn clean(run: &mut Run, step: &str) -> Vec<Action> {
        let check = check_of(run, step);
        let step = step.to_string();
        ok(run, Event::Clean { step, check })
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
        assert_eq!(actions, [Notify(News::Approval)]);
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
        assert_eq!(actions, [Notify(News::NeedsYou)]);
        is(&run, "solution", NeedsYou, Some(Why::Question));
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
        assert_eq!(actions, [Notify(News::Approval)]);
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
            let [Send { chat, text }] = &actions[..] else {
                panic!("{actions:?}");
            };
            assert_eq!(chat, "solution");
            assert!(text.contains("could not be taken"), "{text}");
            is(&run, "solution", Working, None);
        }
        let actions = turn(&mut run, "solution", BAD);
        assert_eq!(actions, [Notify(News::NeedsYou)]);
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
            [send("solution", prompts::sent_back("Smaller, please"))]
        );
        assert!(prompts::sent_back("Smaller, please").contains("Smaller, please"));
        is(&run, "solution", Working, None);
        is(&run, "approval", Waiting, None);
        refused(&mut run, comment());
        refused(&mut run, approved(1));
        let actions = turn(&mut run, "solution", &proposal("Two"));
        assert_eq!(actions, [Notify(News::Approval)]);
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
        assert_eq!(dirty(&mut run, "code"), [Notify(News::NeedsYou)]);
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
        assert_eq!(clean(&mut run, "code"), [Notify(News::Ready)]);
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
        assert_eq!(ok(&mut run, unread(2)), [Notify(News::NeedsYou)]);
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
        assert_eq!(actions, [Notify(News::NeedsYou)]);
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
        let told = prompts::repos_added(&notes(&[place("web")]));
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
        assert_eq!(actions, [Notify(News::NeedsYou)]);
        assert_eq!(run.offered.as_ref().unwrap().text, "Two");
        assert_eq!(run.approved.as_ref().unwrap().text, "One");
        is(&run, "code", Working, None);
        is(&run, "approval", Done, None);
        // Nor does it hold up the end.
        ok(&mut run, end("code", CODE));
        assert_eq!(clean(&mut run, "code"), [Notify(News::Ready)]);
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
        };
        let actions = ok(&mut run, event);
        let places = [place("api"), place("web")];
        let two = run.approved.clone().unwrap();
        assert_eq!(two.text, "Two");
        assert_eq!(
            actions,
            [send("code", prompts::new_solution(&two, &notes(&places)))]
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
        begin(&mut run, "code2");
        ok(&mut run, started("code2"));
        turn(&mut run, "solution", &proposal("Two"));
        let actions = ok(&mut run, approved(2));
        let told = |chat, run: &Run| {
            let text = prompts::new_solution(run.approved.as_ref().unwrap(), &run.place_notes());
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
        assert_eq!(clean(&mut run, "code2"), [Notify(News::Ready)]);
    }

    #[test]
    fn a_stopped_edit_step_is_told_only_after_its_end() {
        let mut run = two_codes();
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        begin(&mut run, "code2");
        ok(&mut run, started("code2"));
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
        begin(&mut run, "code2");
        ok(&mut run, started("code2"));
        // The user wrote to the first one, and then stopped both.
        ok(&mut run, started("code"));
        assert_eq!(ok(&mut run, Event::Stop), [stop("code"), stop("code2")]);
        ok(&mut run, stopped("code"));
        ok(&mut run, stopped("code2"));
        assert_eq!(ok(&mut run, Event::Continue), [go_on("code")]);
        is(&run, "code2", Waiting, None);
        turn(&mut run, "code", "Renamed.");
        assert_eq!(clean(&mut run, "code"), [go_on("code2")]);
    }

    #[test]
    fn a_new_solution_reaches_a_step_that_stands() {
        let offer = |run: &mut Run| {
            turn(run, "solution", &proposal("Two"));
        };
        let told = |run: &Run| {
            let text = prompts::new_solution(run.approved.as_ref().unwrap(), &run.place_notes());
            send("code", text)
        };
        // A limit still has to pass.
        let mut run = in_code();
        ok(&mut run, fail("code", "limit", Some(500)));
        offer(&mut run);
        assert_eq!(ok(&mut run, approved(2)), []);
        is(&run, "code", Interrupted, Some(Why::Limit { until: 500 }));
        // Unless the user writes first: then it joins that turn.
        let mut wrote = run.clone();
        assert_eq!(ok(&mut wrote, started("code")), [told(&run)]);
        is(&wrote, "code", Working, None);
        assert_eq!(run.apply(Event::Tick, 500), Ok(vec![told(&run)]));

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
        let text = prompts::new_solution(run.approved.as_ref().unwrap(), &run.place_notes());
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
            assert_eq!(actions, [Notify(News::NeedsYou)]);
            is(&run, "code", NeedsYou, failed(&format!("it {code}")));
        }
        for code in ["auth", "not_found", "folder"] {
            let mut run = in_code();
            let actions = ok(&mut run, fail("code", code, None));
            assert_eq!(actions, [Notify(News::NeedsYou)]);
            is(&run, "code", NeedsYou, failed(&format!("it {code}")));
            // Claude never worked: the retry gives the task again, same chat.
            assert_eq!(ok(&mut run, retry("code")), []);
            assert_eq!(run.startable(), ["code"]);
            assert_eq!(run.steps["code"].chat.as_deref(), Some("code"));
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
        assert_eq!(actions, [Notify(News::NeedsYou)]);
    }

    #[test]
    fn a_limit_waits_for_its_reset() {
        let limit = |until| Some(Why::Limit { until });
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
        assert_eq!(run.apply(Event::Continue, 600), Ok(vec![go_on("code")]));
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
        assert_eq!(actions, [Notify(News::Approval)]);
        ok(&mut run, approved(1));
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
        begin(&mut run, "solution");
        ok(&mut run, started("solution"));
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
        assert_eq!(clean(&mut run, "code"), [Notify(News::Ready)]);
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

    #[test]
    fn a_new_analysis() {
        let redone = |at| Event::AnalysisRedone { at };
        let told = || send("solution", prompts::analysis_redone());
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
        begin(&mut run, "solution");
        ok(&mut run, Event::Stop);
        ok(&mut run, Event::Continue);
        ok(&mut run, started("solution"));
        assert_eq!(ok(&mut run, redone(50)), []);
        assert_eq!(ok(&mut run, stopped("solution")), [told()]);

        let mut run = in_code();
        assert_eq!(ok(&mut run, redone(50)), []);
        assert!(run.task_changed);
        run.task_changed = false;
        assert_eq!(run, in_code());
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
        // Told by a message that could not be sent.
        let mut run = in_code();
        assert_eq!(ok(&mut run, fail("code", "gone", None)), []);
        is(&run, "code", NeedsYou, Some(Why::ChatDeleted));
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
        assert_eq!(serde_json::from_str::<Run>(&json).unwrap(), run);

        // A file from before a hidden field was there.
        let mut old = serde_json::to_value(&run).unwrap();
        let step = old["steps"]["code"].as_object_mut().unwrap();
        for hidden in [
            "bad_blocks",
            "dirty",
            "retried",
            "turn_since",
            "sent",
            "briefed",
            "cut",
            "check",
            "checking",
            "reopened",
            "owed",
        ] {
            assert!(step.remove(hidden).is_some(), "{hidden}");
        }
        serde_json::from_value::<Run>(old).unwrap();
    }

    #[test]
    fn the_implementer_gets_the_solution_and_its_worktrees() {
        let told = |run: &Run, id: &str| {
            let step = run.scheme.step(id).unwrap();
            prompts::first_message(run, step, Path::new("/a/K-1.md"))
        };
        let run = new_run();
        let text = told(&run, "solution");
        for part in ["K-1: Add a field", "Propose a solution.", "/a/K-1.md"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("Work in:"), "{text}");

        // What was proposed later and not approved is not passed on.
        let mut run = two_codes();
        turn(&mut run, "solution", &proposal("Two"));
        ok(&mut run, end("code", CODE));
        clean(&mut run, "code");
        let text = told(&run, "code");
        for part in ["Implement the approved", "One", "- api: /w/K-1/api"] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("Two") && !text.contains("- api: All"));
        assert!(told(&run, "code2").contains("- api: All"));
    }

    #[test]
    fn silence_is_told_once_a_turn() {
        let silent = || Event::Silent {
            step: "code".into(),
        };
        let mut run = in_code();
        assert_eq!(ok(&mut run, silent()), [Notify(News::Silent)]);
        assert!(run.steps["code"].silent);
        ignored(&mut run, silent());
        ok(&mut run, end("code", QUESTION));
        assert!(!run.steps["code"].silent);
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
        assert_eq!(ok(&mut run, event), [Notify(News::NeedsYou)]);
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
        assert_eq!(clean(&mut run, "code"), [Notify(News::Ready)]);
    }
}
