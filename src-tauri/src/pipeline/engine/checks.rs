//! The checks of code that is done: Unit QA looks at its tests, revmux at the code,
//! Manual QA at how it fits the plan for the stand, and commands tell by their exit
//! code. They run side by side. What all have found is dealt with at once, when none
//! works any more, and holds for the commits it was found in.

use super::*;
use crate::pipeline::command_step::CommandRun;
use crate::pipeline::findings::{Finder, Finding, Stand};
use crate::pipeline::fixing::{self, Facts, Next, Spot};
use crate::pipeline::result::{TestCheck, Verdict};
use crate::pipeline::stand::StandCheck;

impl Run {
    pub fn review_step(&self) -> Option<String> {
        let mut steps = self.scheme.steps.iter();
        let step = steps.find(|s| s.kind == PipeKind::Revmux)?;
        Some(step.id.clone())
    }

    pub fn is_review(&self, id: &str) -> bool {
        let step = self.scheme.step(id);
        step.is_some_and(|s| s.kind == PipeKind::Revmux)
    }

    /// Whose findings in the book are those of this check.
    fn finder(&self, id: &str) -> Option<Finder> {
        if self.is_review(id) {
            Some(Finder::Review)
        } else {
            self.checks_stand(id).then_some(Finder::Stand)
        }
    }

    /// It runs a command.
    pub fn is_command(&self, id: &str) -> bool {
        let step = self.scheme.step(id);
        step.is_some_and(|s| matches!(s.kind, PipeKind::Command { .. }))
    }

    /// A check jirmux runs itself: it has no agent and no chat.
    pub fn runs_itself(&self, id: &str) -> bool {
        self.scheme.step(id).is_some_and(|s| s.kind.runs_itself())
    }

    /// In the order of the scheme.
    fn checks(&self) -> Vec<String> {
        let steps = self.scheme.steps.iter().map(|s| &s.id);
        let checks = steps.filter(|id| self.is_check(id));
        checks.cloned().collect()
    }

    pub fn has_checks(&self) -> bool {
        !self.checks().is_empty()
    }

    /// A check is put off while a step before it works again. One that was made on
    /// other commits does not count, however it was found out that they are others.
    pub(super) fn settle_checks(&mut self, now: i64, actions: &mut Vec<Action>) {
        for id in self.checks() {
            let (itself, led_to, holds) =
                (self.runs_itself(&id), self.led_to(&id), self.holds(&id));
            let nothing = match led_to {
                true => self.nothing_to_check(&id),
                false => None,
            };
            let Some(s) = self.steps.get_mut(&id) else {
                continue;
            };
            // An agent is owed a word first, see `resume`; one that was left out has
            // no chat.
            let by_itself = itself || s.chat.is_none();
            let ended = s.state == PipeState::Done || s.has_found();
            let outdated = !s.checked.is_empty() && s.checked != self.commits;
            match s.state {
                PipeState::Waiting if nothing.is_some() => {
                    s.result = nothing;
                    s.finish(now);
                }
                PipeState::Waiting if by_itself && led_to && holds => {
                    self.conclude(&id, now, actions)
                }
                PipeState::Waiting => {}
                _ if !led_to => {
                    if itself {
                        s.close_turn(now);
                    }
                    s.put_off(&id, actions);
                }
                _ if ended && outdated => {
                    s.check_anew();
                    s.set(PipeState::Waiting, None);
                }
                _ => {}
            }
        }
    }

    /// The result of a check by an agent whose plan has no points, or was left out.
    fn nothing_to_check(&self, id: &str) -> Option<StepResult> {
        match self.result_kind(id)? {
            ResultKind::StandCheck => {
                let nothing = self.stand_plan().is_none_or(|p| p.points.is_empty());
                nothing.then(|| StepResult::StandCheck(StandCheck::default()))
            }
            ResultKind::TestCheck => {
                let nothing = self.test_plan().is_some_and(|p| p.points.is_empty());
                nothing.then(|| StepResult::TestCheck(TestCheck::default()))
            }
            _ => None,
        }
    }

    /// What the checks have found waits until no other one is to come. Then it goes
    /// back by itself, or to the user.
    pub(super) fn settle_found(&mut self, now: i64, actions: &mut Vec<Action>) {
        let (checks, loops) = (self.checks(), self.loops());
        let mut found = Vec::new();
        for id in self.ids(StepRun::has_found) {
            let waits = checks.iter().any(|other| {
                let after = self.scheme.ancestors(other).contains(&id);
                *other != id && !after && self.is_to_come(other)
            });
            let known = self.is(&id, PipeState::Found);
            // The rule sends all at once: also what a check that has failed may find.
            let failed = |other: &String| {
                self.is(other, PipeState::NeedsYou) && !self.steps[other].has_found()
            };
            let held = known && loops && (self.paused || checks.iter().any(failed));
            if waits || held {
                self.set_found(&id, PipeState::Found, None);
            } else if known {
                self.set_found(&id, PipeState::NeedsYou, Some(self.why_found(&id)));
                found.push(id);
            }
        }
        let Some(first) = found.first() else {
            return;
        };
        if loops {
            let facts = self.facts(&found);
            match fixing::next(&self.fixing, &facts) {
                Next::Send => {
                    if self.send_all(first, &[], now, actions).is_ok() {
                        self.fixing.sent(facts);
                        self.fixing.rounds += 1;
                        // They are made anew once it is done.
                        return self.settle_checks(now, actions);
                    }
                }
                Next::Clear => {
                    for id in &found {
                        if let Some(s) = self.steps.get_mut(id) {
                            s.finish(now);
                        }
                    }
                    return;
                }
                Next::Hold(hold) => {
                    self.fixing.hold = Some(hold);
                    for id in &found {
                        self.set_found(id, PipeState::NeedsYou, Some(self.why_found(id)));
                    }
                }
                Next::Disputes => {}
            }
        }
        actions.push(notify(News::NeedsYou, first));
    }

    fn set_found(&mut self, id: &str, state: PipeState, why: Option<Why>) {
        if let Some(s) = self.steps.get_mut(id) {
            s.set(state, why);
        }
    }

    /// What the user is called for, by a check that has found something.
    fn why_found(&self, id: &str) -> Why {
        match self.fixing.hold {
            Some(hold) => Why::Loop { hold },
            _ if self.is_review(id) => Why::Findings,
            _ if self.is_command(id) => Why::Command,
            _ if self.checks_stand(id) => Why::Stand,
            _ => Why::Tests,
        }
    }

    /// What is found goes back by itself, though not while the run is paused.
    fn loops(&self) -> bool {
        let handed = self.factory.as_ref().is_some_and(|handed| handed.fixes);
        handed && !self.fixing.is_off() && !self.issue.is_done()
    }

    /// What these checks have found.
    fn facts(&self, ids: &[String]) -> Facts {
        let mut facts = Facts {
            commits: self.commits.clone(),
            changed_at: self.task_changed.then_some(self.analysis_at),
            ..Facts::default()
        };
        for id in ids {
            if let Some(finder) = self.finder(id) {
                let open = self.book.open_of(finder);
                let (grave, minor): (Vec<_>, Vec<_>) = open.partition(|f| f.is_grave());
                facts.grave.extend(grave.into_iter().map(|f| match f.point {
                    Some(point) => Spot::Stand(point),
                    None => Spot::File {
                        repo: f.repo.clone(),
                        file: f.file.clone(),
                    },
                }));
                facts.minor += minor.len();
                facts.disputes += self.book.disputes_of(finder).count();
            } else if let Some(StepResult::TestCheck(check)) = &self.steps[id].result {
                let points = check.points.iter();
                let points = points.filter(|p| p.verdict != Verdict::Passed);
                facts.grave.extend(points.map(|p| Spot::Point(p.id)));
                let failures = check.failures.iter().cloned();
                facts.grave.extend(failures.map(Spot::Failure));
            }
            facts
                .grave
                .extend(self.failed_commands(id).map(|(_, r)| Spot::Command {
                    step: id.clone(),
                    repo: r.repo.clone(),
                    output: r.output.clone(),
                }));
        }
        facts
    }

    /// Of a step that runs a command: the command, and where it has failed.
    fn failed_commands(&self, id: &str) -> impl Iterator<Item = (&str, &CommandRun)> {
        let step = self.scheme.step(id).map(|s| &s.kind);
        let result = self.steps.get(id).and_then(|s| s.result.as_ref());
        let found = match (step, result) {
            (Some(PipeKind::Command { command, .. }), Some(StepResult::Command { runs })) => {
                Some((command.as_str(), runs))
            }
            _ => None,
        };
        found.into_iter().flat_map(|(command, runs)| {
            let failed = runs.iter().filter(|r| r.has_failed());
            failed.map(move |run| (command, run))
        })
    }

    /// The findings that wait for the user: the grave ones, and the disputed.
    pub fn left(&self) -> (usize, usize) {
        let facts = self.facts(&self.ids(StepRun::has_found));
        (facts.grave.len(), facts.disputes)
    }

    /// The user may let the loop go on with what this check has found.
    pub fn can_loop_on(&self, id: &str) -> bool {
        let handed = self.factory.as_ref().is_some_and(|handed| handed.fixes);
        handed && self.fixing.is_off() && self.asks_about_found(id)
    }

    /// The user lets the loop go on.
    pub(super) fn loop_on(&mut self, tokens: u64) -> Result<(), String> {
        let no_tokens = |s: &StepRun| s.why == Some(Why::NoTokens);
        let review = self.review_step();
        let review = review.filter(|id| self.steps.get(id).is_some_and(no_tokens));
        if let Some(id) = review {
            self.fixing.allowed = self.book.tokens.saturating_add(tokens);
            self.step_mut(&id)?.set(PipeState::Waiting, None);
            return Ok(());
        }
        let mut found = self.checks();
        found.retain(|id| self.can_loop_on(id));
        if found.is_empty() {
            return Err("The loop has not stopped".into());
        }
        self.fixing = self.fixing.anew(self.analysis_at);
        for id in found {
            // See `settle_found`.
            self.set_found(&id, PipeState::Found, None);
        }
        Ok(())
    }

    /// The end of the check is still to come, without a decision of the user's.
    fn is_to_come(&self, id: &str) -> bool {
        use PipeState::{Interrupted, Waiting, Working};
        let mut states = [Waiting, Working, Interrupted].into_iter();
        states.any(|state| self.is(id, state))
    }

    /// The result of a check that is known says how the step stands.
    pub(super) fn conclude(&mut self, id: &str, now: i64, actions: &mut Vec<Action>) {
        let (review, finder) = (self.is_review(id), self.finder(id));
        let skipped = self.steps.get(id).is_some_and(|s| s.skipped);
        let left = finder.is_some_and(|finder| {
            // No other commits have come, so nothing is fixed.
            self.book.reopen(finder);
            // Without a review what is minor passes. What is grave, or disputed, is
            // still the user's to decide about.
            let mut open = self.book.open_of(finder);
            open.any(|f| !skipped || f.is_grave()) || self.book.disputes_of(finder).next().is_some()
        });
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let found = match &s.result {
            _ if review => left,
            Some(StepResult::TestCheck(check)) => !check.is_good(),
            Some(StepResult::Command { runs }) => runs.iter().any(CommandRun::has_failed),
            Some(StepResult::StandCheck(_)) => left,
            None if skipped => left,
            _ => return s.need(id, Why::Question, actions),
        };
        if !found || s.accepted {
            s.finish(now);
        } else {
            s.owed.clear();
            s.reopened = false;
            // See `settle_found`.
            s.set(PipeState::Found, None);
        }
    }

    /// Whether the check still says all it is asked for: nothing has come up since,
    /// or what has left the commits as they were.
    pub(super) fn holds(&self, id: &str) -> bool {
        self.steps.get(id).is_some_and(|s| {
            let mut owed = s.owed.iter();
            !s.checked.is_empty()
                && s.checked == self.commits
                && owed.all(|o| matches!(o, Owed::Recheck | Owed::GoOn))
        })
    }

    /// The commits there are, as read when a check goes on or begins. If they are
    /// not those an agent has checked, nothing of that work counts. What has ended is
    /// for `settle_checks`, and a review looks by itself.
    pub(super) fn look_from(&mut self, commits: Commits, actions: &mut Vec<Action>) {
        let same = std::mem::replace(&mut self.commits, commits.clone()) == commits;
        for id in self.checks() {
            if self.agent_checks(&id) {
                self.check_from(&id, commits.clone(), same, actions);
            }
        }
    }

    fn check_from(&mut self, id: &str, commits: Commits, same: bool, actions: &mut Vec<Action>) {
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        s.works_on.get_or_insert(commits);
        if same {
            return;
        }
        // One that was cut may have read its task already.
        let begins = s.owes_task() && !s.owed.contains(&Owed::GoOn);
        let begins = begins || s.owed.contains(&Owed::Recheck);
        if s.chat.is_none() || begins || s.state == PipeState::Done || s.has_found() {
            return;
        }
        s.check_anew();
        if s.state == PipeState::Working {
            self.tell(id, actions);
        }
    }

    fn asks_about_found(&self, id: &str) -> bool {
        self.is(id, PipeState::NeedsYou) && self.steps[id].has_found()
    }

    /// The checks whose findings the user decides about together with those of
    /// `id`: they go to the same steps.
    fn found_with(&self, id: &str) -> Result<Vec<String>, String> {
        if !self.asks_about_found(id) {
            return Err(format!("The step `{id}` has found nothing to decide about"));
        }
        let mut all = self.checks();
        all.retain(|other| self.asks_about_found(other) && self.fixes(other) == self.fixes(id));
        Ok(all)
    }

    /// The steps that are sent what this one has found: one, or all parts of the
    /// task, each what is of its repositories.
    fn fixes(&self, id: &str) -> Vec<&str> {
        let before = self.scheme.ancestors(id);
        let writes = |s: &&PipeStep| s.result_kind() == Some(ResultKind::Code);
        let steps = self.scheme.steps.iter();
        let last = steps.rev().find(|s| before.contains(&s.id) && writes(s));
        match last {
            Some(last) if last.is_part() => self.scheme.parts().map(|s| s.id.as_str()).collect(),
            last => last.map(|s| s.id.as_str()).into_iter().collect(),
        }
    }

    /// The checks whose findings are in the book.
    fn finders(&self) -> Vec<String> {
        let mut all = self.checks();
        all.retain(|id| self.finder(id).is_some());
        all
    }

    /// The step answers the findings of the book.
    pub(super) fn fixes_found(&self, id: &str) -> bool {
        let mut finders = self.finders().into_iter();
        finders.any(|check| self.fixes(&check).contains(&id))
    }

    /// The agent that would be sent what this check and the others have found.
    pub fn findings_to(&self, id: &str) -> Option<&str> {
        let all = self.found_with(id).ok()?;
        let sends = |id: &String| match self.finder(id) {
            Some(finder) => self.book.open_of(finder).next().is_some(),
            None => true,
        };
        if !all.iter().any(sends) {
            return None;
        }
        let code = *self.fixes(id).first()?;
        let agent = self.scheme.agent_of(code, &self.agents)?;
        Some(&agent.name)
    }

    /// By the user, who has then dealt with whatever has stopped the loop.
    pub(super) fn send_findings(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        self.send_with(id, &[], now, actions)
    }

    /// `also`: findings that go along, whichever check has found them.
    fn send_with(
        &mut self,
        id: &str,
        also: &[u32],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let facts = self.facts(&self.found_with(id)?);
        self.send_all(id, also, now, actions)?;
        self.fixing.sent(facts);
        self.fixing.answer();
        Ok(())
    }

    fn send_all(
        &mut self,
        id: &str,
        also: &[u32],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let all = self.found_with(id)?;
        let to: Vec<String> = self.fixes(id).into_iter().map(String::from).collect();
        if to.is_empty() {
            return Err("No step before it writes code".into());
        }
        let finders: Vec<_> = all.iter().filter_map(|id| self.finder(id)).collect();
        let found = self.book.send(&finders, also);
        let mut results = all.iter().filter_map(|id| self.steps[id].result.as_ref());
        let check = results.find_map(|result| match result {
            StepResult::TestCheck(check) => Some(check),
            _ => None,
        });
        let commands = all.iter().flat_map(|id| self.failed_commands(id));
        let commands: Vec<_> = commands.collect();
        if check.is_none() && found.is_empty() && commands.is_empty() {
            return Err("Nothing is left to send".into());
        }
        let mut messages = Vec::new();
        for code in to {
            let own = |repo: &str| self.owns(&code, repo);
            let check = check.map(|check| self.check_for(&code, check));
            let check = check.filter(|check| !check.is_good());
            let mut commands = commands.clone();
            commands.retain(|(_, run)| own(&run.repo));
            let mut found = found.clone();
            found.retain(|f| own(&f.repo));
            if check.is_some() || !commands.is_empty() || !found.is_empty() {
                let text = prompts::findings(check.as_ref(), &commands, &found);
                messages.push((code, Owed::Findings(text)));
            }
        }
        // None is done any more before the first goes on: a part waits for those
        // before it.
        for (code, findings) in &messages {
            let s = self.step_mut(code)?;
            s.start_counting_again();
            s.owe(findings.clone());
            s.set(PipeState::Waiting, None);
        }
        for (code, _) in messages {
            self.resume(&code, now, actions);
        }
        Ok(())
    }

    /// What of the check of the tests is for the step. A failure outside the plan is
    /// a text: it is for the parts whose repositories it names, or for all.
    pub(super) fn check_for(&self, id: &str, check: &TestCheck) -> TestCheck {
        let mut check = check.clone();
        check.points.retain(|p| self.owns(id, &p.repo));
        check.failures.retain(|text| {
            let named = |s: &&PipeStep| s.repos().iter().any(|r| is_named(text, r));
            let named: Vec<_> = self.scheme.parts().filter(named).collect();
            named.is_empty() || named.iter().any(|s| s.id == id)
        });
        check
    }

    pub(super) fn accept_findings(&mut self, id: &str, now: i64) -> Result<(), String> {
        for id in self.found_with(id)? {
            let s = self.step_mut(&id)?;
            s.accepted = true;
            s.finish(now);
        }
        self.fixing.answer();
        Ok(())
    }

    /// The findings a new chat of this step has to answer, and knows nothing of.
    pub(super) fn unanswered(&self, id: &str) -> Option<Owed> {
        let mut sent = self.book.findings.clone();
        sent.retain(|f| f.stand == Stand::Sent && self.owns(id, &f.repo));
        let some = !sent.is_empty() && self.fixes_found(id);
        some.then(|| Owed::Findings(prompts::findings(None, &[], &sent)))
    }

    /// The user may go on without this step, which could not be made.
    pub fn can_skip(&self, id: &str) -> bool {
        let Some(s) = self
            .steps
            .get(id)
            .filter(|s| s.state == PipeState::NeedsYou)
        else {
            return false;
        };
        // Nothing of the code hangs on Manual QA: not on its questions either.
        let plans = self.result_kind(id) == Some(ResultKind::StandPlan);
        if plans || self.checks_stand(id) {
            return !s.has_found();
        }
        let fails = matches!(
            s.why,
            Some(Why::NoTokens | Why::NoRevmux | Why::Failed { .. })
        );
        self.runs_itself(id) && fails
    }

    /// The user goes on without a check that could not be made.
    pub(super) fn skip_check(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let can = self.can_skip(id);
        let (commits, finder) = (self.commits.clone(), self.finder(id));
        let is_check = self.is_check(id);
        let s = self.step_mut(id)?;
        let no_tokens = s.why == Some(Why::NoTokens);
        if !can {
            return Err(format!(
                "The step `{id}` is no check that could not be made"
            ));
        }
        if s.why == Some(Why::ChatDeleted) {
            // Whatever comes later needs a new one.
            s.chat = None;
            s.live = Live::default();
        }
        s.forget_check();
        s.skipped = true;
        if !is_check {
            s.finish(now);
            return Ok(());
        }
        s.checked = commits;
        if let Some(finder) = finder {
            self.book.take_fixed(finder);
        }
        if no_tokens {
            // The user goes on without what the loop goes by.
            self.fixing.users = true;
        }
        self.conclude(id, now, actions);
        Ok(())
    }

    // ---- the review ----

    pub(super) fn review_began(
        &mut self,
        id: &str,
        tokens: u64,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let step = self.scheme.step(id);
        if !step.is_some_and(|s| self.is_review(id) && self.can_start(s)) {
            return Err(format!("The step `{id}` cannot start now"));
        }
        let (used, first) = (self.book.tokens, self.book.reviewed.is_empty());
        if self.loops() && !fixing::may_review(&self.fixing, used, tokens, first) {
            self.step_mut(id)?.need(id, Why::NoTokens, actions);
            return Ok(());
        }
        let s = self.step_mut(id)?;
        let (step, check) = (id.to_string(), s.begin_own(now));
        // For the check of the tests: the user may have committed something since.
        actions.push(Action::ReadCommits);
        actions.push(Action::Review { step, check });
        Ok(())
    }

    /// One that comes late is about code that was changed, or was stopped.
    pub(super) fn review_ended(
        &mut self,
        id: &str,
        check: u32,
        outcome: Result<Reviewed, Failure>,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let s = self.step_mut(id)?;
        if !s.awaits(check) {
            return Ok(());
        }
        s.close_turn(now);
        match outcome {
            Ok(Reviewed {
                mut reports,
                commits,
            }) => {
                s.tokens += reports.iter().map(|r| r.tokens).sum::<u64>();
                s.checked = commits.clone();
                self.look_from(commits, actions);
                self.book.take(&mut reports);
                self.book.whole = false;
                self.step_mut(id)?.result = Some(StepResult::Review { reports });
                self.conclude(id, now, actions);
            }
            Err(Failure::Limit { until, of }) => s.limited(until, of, now),
            Err(Failure::Missing) => s.need(id, Why::NoRevmux, actions),
            Err(Failure::Stopped) => s.set(PipeState::Interrupted, Some(Why::Stopped)),
            Err(Failure::Other(message)) => self.try_again(id, message, now, actions),
        }
        Ok(())
    }

    // ---- the commands ----

    pub(super) fn command_began(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let step = self.scheme.step(id);
        if !step.is_some_and(|s| self.is_command(id) && self.can_start(s)) {
            return Err(format!("The step `{id}` cannot start now"));
        }
        let check = self.step_mut(id)?.begin_own(now);
        let step = id.to_string();
        actions.push(Action::Command { step, check });
        Ok(())
    }

    pub(super) fn command_ended(
        &mut self,
        id: &str,
        check: u32,
        outcome: Result<Commanded, Broken>,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let s = self.step_mut(id)?;
        if !s.awaits(check) {
            return Ok(());
        }
        s.close_turn(now);
        match outcome {
            Ok(Commanded { runs, commits }) => {
                s.checked = commits.clone();
                s.result = Some(StepResult::Command { runs });
                self.look_from(commits, actions);
                self.conclude(id, now, actions);
            }
            Err(Broken::Stopped) => s.set(PipeState::Interrupted, Some(Why::Stopped)),
            // The same command would only say the same again.
            Err(Broken::Other(message)) => s.need(id, Why::Failed { message }, actions),
        }
        Ok(())
    }

    /// The checks that ask the user about their findings.
    fn asking(&self) -> Vec<String> {
        let mut asking = self.finders();
        asking.retain(|id| self.asks_about_found(id));
        asking
    }

    /// The user may say what becomes of the disputed findings.
    pub fn can_settle(&self) -> bool {
        let asking = self.asking();
        let finders: Vec<_> = asking.iter().filter_map(|id| self.finder(id)).collect();
        // In the loop minor ones may be left: they go along, or stay.
        // What another check has left open was accepted, or is not to be decided now.
        let first = |f: &Finding| finders.contains(&f.finder()) && (f.is_grave() || !self.loops());
        !asking.is_empty() && self.book.disputes().next().is_some() && !self.book.open().any(first)
    }

    /// Where they are asked: whichever check has found them, all are decided at once.
    pub fn can_settle_at(&self, id: &str) -> bool {
        self.can_settle() && self.asking().iter().any(|asks| asks == id)
    }

    pub(super) fn settle_disputes(
        &mut self,
        fix: &[u32],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        if !self.can_settle() {
            return Err("There is no dispute to decide about now".into());
        }
        let asks = self.asking();
        self.book.settle_disputes(fix)?;
        if let Some(first) = asks.first().filter(|_| !fix.is_empty()) {
            // Also those of a check that does not ask now: the user has seen them.
            return self.send_with(first, fix, now, actions);
        }
        for id in asks {
            self.conclude(&id, now, actions);
        }
        Ok(())
    }
}

/// Whether the text has the name as a word of its own: `api` is not in `api-gateway`.
fn is_named(text: &str, repo: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    text.match_indices(repo).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + repo.len()..]);
        !before.ends_with(inside) && !after.starts_with(inside)
    })
}
