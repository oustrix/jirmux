//! The pipeline of one task: what happened goes in, what to do comes out. Pure:
//! no clock, no files, no locks, so that every rule can be tested by itself.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::agents::{Access, Agent};
use super::command_step::{Broken, Commanded};
use super::evidence;
use super::factory::{self, Choice, HandOver, Hold, Pick};
use super::findings::{Book, Report};
use super::fixing::{Fixing, LoopHold};
use super::parts;
use super::prompts;
use super::result::{Block, Research, Solution, StepResult, TestPlan, WantedRepo, read_block};
use super::revmux::Failure;
use super::scheme::{PipeKind, PipeStep, ResultKind, Scheme};
use super::stand::StandPlan;
use super::stored::Touched;
use crate::chat::manager::{ChatError, Ran, Taken, TurnAnswer, TurnEnd};
use crate::jira::{Issue, TaskKind};

mod approval;
mod checks;
mod divide;
mod queries;
mod resume;
mod turns;
mod types;

use approval::Approver;
pub use types::*;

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
            undivided: None,
            moved: BTreeMap::new(),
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
                if self.runs_itself(&step)
                    || !self.scheme.step(&step).is_some_and(|s| self.can_start(s))
                {
                    return Err(format!("The step `{step}` cannot start now"));
                }
                let unanswered = self.unanswered(&step);
                let checks = self.agent_checks(&step);
                let s = self.step_mut(&step)?;
                s.chat = Some(chat);
                s.ran.clear();
                if checks {
                    s.forget_check();
                    // By another chat, if at all.
                    s.compared.clear();
                }
                s.started_at.get_or_insert(now);
                s.set(PipeState::Working, None);
                // The first message follows, with all that is owed.
                s.owe(Owed::Task);
                // Its repositories may have been another part's when these were sent.
                if !s.owed.iter().any(|o| matches!(o, Owed::Findings(_))) {
                    s.owed.extend(unanswered);
                }
                s.works_on = None;
                self.look_at_commits(&step, actions);
                self.look_at_offer();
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
            Event::OwnStage {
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
            Event::CommandBegan { step } => self.command_began(&step, now, actions)?,
            Event::CommandEnded {
                step,
                check,
                outcome,
            } => self.command_ended(&step, check, outcome, now, actions)?,
            Event::SkipCheck { step } => self.skip_check(&step, now, actions)?,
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
                let taken = self.not_free(&step, asked);
                if !taken.is_empty() {
                    return Err(format!(
                        "Another part of the task has {} by now: refuse it",
                        taken.join(", ")
                    ));
                }
                let repos: Vec<_> = places.iter().map(|p| p.repo.clone()).collect();
                self.add_places(places);
                self.give(&step, &repos);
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
                    s.stop(&id, actions);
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

    /// A step that ends on commits has brought its result, and everything is
    /// committed; after a check that only reads nobody has looked at that.
    fn clean(
        &mut self,
        id: &str,
        commits: Commits,
        touched: Vec<Touched>,
        now: i64,
        actions: &mut Vec<Action>,
    ) {
        let checks = self.agent_checks(id);
        let before = self.commits.clone();
        // A part tells only of its own repositories.
        self.commits.extend(commits.clone());
        if self.looks_for_data(id) {
            self.scanned.extend(commits.clone());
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
        if let Some(StepResult::StandCheck(check)) = &s.result {
            let last = std::mem::replace(&mut s.compared, s.checked.clone());
            self.book.take_stand(check.findings(), last == s.checked);
        }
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
        let mut writers = self.ids(|s| s.state == PipeState::Done);
        writers.retain(|id| self.looks_for_data(id));
        let Some(last) = writers.last() else {
            return self.look_from(commits, actions);
        };
        let mut asks: Vec<(String, Why)> = Vec::new();
        match touched {
            Ok(touched) => {
                self.scanned = commits.clone();
                let mut left = self.unseen(last, touched);
                // Each of its own repositories: it is looked at again there.
                for id in writers.iter().rev() {
                    let own = |t: &Touched| self.owns(id, &t.repo);
                    let (files, others): (Vec<_>, Vec<_>) = left.into_iter().partition(own);
                    left = others;
                    if !files.is_empty() {
                        asks.push((id.clone(), Why::StoredData { files }));
                    }
                }
            }
            Err(message) => asks.push((last.clone(), Why::Failed { message })),
        }
        if asks.is_empty() {
            return self.look_from(commits, actions);
        }
        self.commits = commits;
        for (id, why) in asks {
            if let Some(s) = self.steps.get_mut(&id) {
                s.need(&id, why, actions);
            }
        }
    }

    fn look_at_commits(&self, id: &str, actions: &mut Vec<Action>) {
        // Once for all that go on together.
        if self.agent_checks(id) && !actions.contains(&Action::ReadCommits) {
            actions.push(Action::ReadCommits);
        }
    }

    /// What the check of a plan has said, and found, was about another one.
    fn plan_changed(&mut self, check: ResultKind, actions: &mut Vec<Action>) {
        if check == ResultKind::StandCheck {
            self.book.forget_stand();
        }
        if let Some(check) = self.step_with(check)
            && let Some(s) = self.steps.get_mut(&check)
            && s.why != Some(Why::ChatDeleted)
        {
            s.compared.clear();
            s.check_anew();
            s.put_off(&check, actions);
        }
    }

    /// A step that has begun is told the plan that was just made or changed; the
    /// first message names it by itself. A part whose points are as before is not.
    fn deliver_plan(
        &mut self,
        from: &str,
        last: Option<&TestPlan>,
        plan: &TestPlan,
        actions: &mut Vec<Action>,
    ) {
        self.plan_changed(ResultKind::TestCheck, actions);
        for step in self.scheme.steps.clone() {
            let same =
                last.is_some_and(|l| self.plan_for(&step.id, l) == self.plan_for(&step.id, plan));
            let Some(s) = self.steps.get_mut(&step.id).filter(|_| !same) else {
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
}

fn notify(news: News, step: &str) -> Action {
    Action::Notify {
        news,
        step: step.into(),
    }
}

#[cfg(test)]
mod tests;
