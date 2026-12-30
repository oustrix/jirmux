//! The checks of code that is done: Unit QA looks at its tests, revmux at the code,
//! and commands tell by their exit code. They run side by side. What all have found is dealt with at once, when none
//! works any more, and holds for the commits it was found in.

use super::*;
use crate::pipeline::command_step::CommandRun;
use crate::pipeline::findings::{Finding, Stand};
use crate::pipeline::fixing::{self, Facts, Next, Spot};
use crate::pipeline::result::{TestCheck, Verdict};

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
        let checks = steps.filter(|id| self.checks_tests(id) || self.runs_itself(id));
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
            let no_points = || self.test_plan().is_some_and(|p| p.points.is_empty());
            let nothing = !itself && led_to && no_points();
            let Some(s) = self.steps.get_mut(&id) else {
                continue;
            };
            let ended = s.state == PipeState::Done || s.has_found();
            let outdated = !s.checked.is_empty() && s.checked != self.commits;
            match s.state {
                PipeState::Waiting if nothing => {
                    s.result = Some(StepResult::TestCheck(TestCheck::default()));
                    s.finish(now);
                }
                // Unit QA is owed a word first: see `resume`.
                PipeState::Waiting if itself && led_to && holds => self.conclude(&id, now, actions),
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
                    if self.send_all(first, now, actions).is_ok() {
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
            if self.is_review(id) {
                let (grave, minor): (Vec<_>, Vec<_>) = self.book.open().partition(|f| f.is_grave());
                facts.grave.extend(grave.into_iter().map(|f| Spot::File {
                    repo: f.repo.clone(),
                    file: f.file.clone(),
                }));
                facts.minor = minor.len();
                facts.disputes = self.book.disputes().count();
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
        let review = self.is_review(id);
        let skipped = self.steps.get(id).is_some_and(|s| s.skipped);
        if review {
            // No other commits have come, so nothing is fixed.
            self.book.reopen();
        }
        // Without a review what is minor passes. What is grave, or disputed, is still
        // the user's to decide about.
        let mut open = self.book.open().filter(|f| !skipped || f.is_grave());
        let left = open.next().is_some() || self.book.disputes().next().is_some();
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let found = match &s.result {
            _ if review => left,
            Some(StepResult::TestCheck(check)) => !check.is_good(),
            Some(StepResult::Command { runs }) => runs.iter().any(CommandRun::has_failed),
            None if skipped => false,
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
    /// not those Unit QA has worked on, nothing of that work counts. What has ended
    /// is for `settle_checks`, and a review looks by itself.
    pub(super) fn look_from(&mut self, commits: Commits, actions: &mut Vec<Action>) {
        let same = std::mem::replace(&mut self.commits, commits.clone()) == commits;
        let Some(id) = self.step_with(ResultKind::TestCheck) else {
            return;
        };
        let Some(s) = self.steps.get_mut(&id) else {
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
            self.tell(&id, actions);
        }
    }

    fn asks_about_found(&self, id: &str) -> bool {
        self.is(id, PipeState::NeedsYou) && self.steps[id].has_found()
    }

    /// The checks whose findings the user decides about together with those of
    /// `id`: they go to the same step.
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
        let mut code: Vec<_> = steps
            .filter(|s| before.contains(&s.id) && writes(s))
            .collect();
        if code.last().is_some_and(|last| last.is_part()) {
            code.retain(|s| s.is_part());
        } else {
            code.drain(..code.len().saturating_sub(1));
        }
        code.into_iter().map(|s| s.id.as_str()).collect()
    }

    /// The step answers the findings of the review.
    pub(super) fn fixes_reviewed(&self, id: &str) -> bool {
        let review = self.review_step();
        review.is_some_and(|review| self.fixes(&review).contains(&id))
    }

    /// The agent that would be sent what this check and the others have found.
    pub fn findings_to(&self, id: &str) -> Option<&str> {
        let all = self.found_with(id).ok()?;
        let open = self.book.open().next().is_some();
        if !all.iter().any(|id| open || !self.is_review(id)) {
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
        let facts = self.facts(&self.found_with(id)?);
        self.send_all(id, now, actions)?;
        self.fixing.sent(facts);
        self.fixing.answer();
        Ok(())
    }

    fn send_all(&mut self, id: &str, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        let all = self.found_with(id)?;
        let to: Vec<String> = self.fixes(id).into_iter().map(String::from).collect();
        if to.is_empty() {
            return Err("No step before it writes code".into());
        }
        let review = match all.iter().any(|id| self.is_review(id)) {
            true => self.book.send(),
            false => Vec::new(),
        };
        let mut results = all.iter().filter_map(|id| self.steps[id].result.as_ref());
        let check = results.find_map(|result| match result {
            StepResult::TestCheck(check) => Some(check),
            _ => None,
        });
        let commands = all.iter().flat_map(|id| self.failed_commands(id));
        let commands: Vec<_> = commands.collect();
        if check.is_none() && review.is_empty() && commands.is_empty() {
            return Err("Nothing is left to send".into());
        }
        let mut messages = Vec::new();
        for code in to {
            let own = |repo: &str| self.owns(&code, repo);
            let check = check.map(|check| self.check_for(&code, check));
            let check = check.filter(|check| !check.is_good());
            let mut commands = commands.clone();
            commands.retain(|(_, run)| own(&run.repo));
            let mut review = review.clone();
            review.retain(|f| own(&f.repo));
            if check.is_some() || !commands.is_empty() || !review.is_empty() {
                let text = prompts::findings(check.as_ref(), &commands, &review);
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
        let parts = || self.scheme.steps.iter().filter(|s| s.is_part());
        let names = |s: &PipeStep, text: &str| s.repos().iter().any(|r| is_named(text, r));
        check.failures.retain(|text| {
            let mine = parts().any(|s| s.id == id && names(s, text));
            mine || !parts().any(|s| names(s, text))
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
        let some = !sent.is_empty() && self.fixes_reviewed(id);
        some.then(|| Owed::Findings(prompts::findings(None, &[], &sent)))
    }

    /// The user goes on without a check that could not be made.
    pub(super) fn skip_check(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let commits = self.commits.clone();
        let (review, itself) = (self.is_review(id), self.runs_itself(id));
        let s = self.step_mut(id)?;
        let no_tokens = s.why == Some(Why::NoTokens);
        let fails = no_tokens || matches!(s.why, Some(Why::NoRevmux | Why::Failed { .. }));
        if !itself || s.state != PipeState::NeedsYou || !fails {
            return Err(format!(
                "The step `{id}` is no check that could not be made"
            ));
        }
        s.forget_check();
        s.checked = commits;
        s.skipped = true;
        if review {
            self.book.take_fixed();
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

    /// The user may say what becomes of the disputed findings.
    pub fn can_settle(&self) -> bool {
        let review = self.review_step();
        let asks = review.is_some_and(|id| self.found_with(&id).is_ok());
        // In the loop minor ones may be left: they go along, or stay.
        let first = |f: &Finding| f.is_grave() || !self.loops();
        asks && self.book.disputes().next().is_some() && !self.book.open().any(first)
    }

    pub(super) fn settle_disputes(
        &mut self,
        fix: &[u32],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let id = self.review_step().ok_or("The factory has no review")?;
        if !self.can_settle() {
            return Err("There is no dispute to decide about now".into());
        }
        self.book.settle_disputes(fix)?;
        if !fix.is_empty() {
            return self.send_findings(&id, now, actions);
        }
        self.conclude(&id, now, actions);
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
