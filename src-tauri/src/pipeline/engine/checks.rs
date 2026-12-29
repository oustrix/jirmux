//! The checks of code that is done: Unit QA looks at its tests, revmux at the code.
//! They run side by side. What both have found is dealt with at once, when neither
//! works any more, and holds for the commits it was found in.

use super::*;
use crate::pipeline::findings::Stand;
use crate::pipeline::result::TestCheck;

impl Run {
    pub fn review_step(&self) -> Option<String> {
        let mut steps = self.scheme.steps.iter();
        let step = steps.find(|s| s.kind == PipeKind::Revmux)?;
        Some(step.id.clone())
    }

    pub(super) fn is_review(&self, id: &str) -> bool {
        let step = self.scheme.step(id);
        step.is_some_and(|s| s.kind == PipeKind::Revmux)
    }

    /// In the order of the scheme.
    fn checks(&self) -> Vec<String> {
        let steps = self.scheme.steps.iter().map(|s| &s.id);
        let checks = steps.filter(|id| self.checks_tests(id) || self.is_review(id));
        checks.cloned().collect()
    }

    /// A check is put off while a step before it works again. One that was made on
    /// other commits does not count, however it was found out that they are others.
    pub(super) fn settle_checks(&mut self, now: i64, actions: &mut Vec<Action>) {
        for id in self.checks() {
            let (review, led_to, holds) = (self.is_review(&id), self.led_to(&id), self.holds(&id));
            let no_points = || self.test_plan().is_some_and(|p| p.points.is_empty());
            let nothing = !review && led_to && no_points();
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
                PipeState::Waiting if review && led_to && holds => self.conclude(&id, now, actions),
                PipeState::Waiting => {}
                _ if !led_to => s.put_off(now, actions),
                _ if ended && outdated => {
                    s.check_anew();
                    s.set(PipeState::Waiting, None);
                }
                _ => {}
            }
        }
    }

    /// What the checks have found waits until no other one is to come.
    pub(super) fn settle_found(&mut self, actions: &mut Vec<Action>) {
        let mut told = false;
        for id in self.ids(StepRun::has_found) {
            let waits = self.checks().iter().any(|other| {
                let after = self.scheme.ancestors(other).contains(&id);
                *other != id && !after && self.is_to_come(other)
            });
            let why = match self.is_review(&id) {
                true => Why::Findings,
                false => Why::Tests,
            };
            let Some(s) = self.steps.get_mut(&id) else {
                continue;
            };
            if waits {
                s.set(PipeState::Found, None);
            } else if s.state == PipeState::Found {
                s.set(PipeState::NeedsYou, Some(why));
                if !std::mem::replace(&mut told, true) {
                    actions.push(notify(News::NeedsYou, &id));
                }
            }
        }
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
        if review {
            // No other commits have come, so nothing is fixed.
            self.book.reopen(|_| true);
        }
        let left = self
            .book
            .open()
            .chain(self.book.disputes())
            .next()
            .is_some();
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let found = match &s.result {
            _ if review => left,
            Some(StepResult::TestCheck(check)) => !check.is_good(),
            _ => return s.need(id, Why::Question, actions),
        };
        if !found || s.accepted || s.skipped {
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
        if std::mem::replace(&mut self.commits, commits.clone()) == commits {
            return;
        }
        let Some(id) = self.step_with(ResultKind::TestCheck) else {
            return;
        };
        let Some(s) = self.steps.get_mut(&id) else {
            return;
        };
        // One that was cut may have read its task already.
        let begins = s.owes_task() && !s.owed.contains(&Owed::GoOn);
        let begins = begins || s.owed.contains(&Owed::Recheck);
        if s.chat.is_none() || begins || s.state == PipeState::Done {
            return;
        }
        s.check_anew();
        if s.state == PipeState::Working {
            self.tell(&id, actions);
        }
    }

    /// The checks whose findings the user decides about together with those of
    /// `id`: they go to the same step.
    fn found_with(&self, id: &str) -> Result<Vec<String>, String> {
        let asks = |id: &str| self.is(id, PipeState::NeedsYou) && self.steps[id].has_found();
        if !asks(id) {
            return Err(format!("The step `{id}` has found nothing to decide about"));
        }
        let mut all = self.checks();
        all.retain(|other| asks(other) && self.fixes(other) == self.fixes(id));
        Ok(all)
    }

    /// The step that is sent what this one has found.
    fn fixes(&self, id: &str) -> Option<&str> {
        let before = self.scheme.ancestors(id);
        let mut steps = self.scheme.steps.iter().rev();
        let writes = |s: &&PipeStep| s.result_kind() == Some(ResultKind::Code);
        let code = steps.find(|s| before.contains(&s.id) && writes(s))?;
        Some(&code.id)
    }

    /// The step answers the findings of the review.
    pub(super) fn fixes_reviewed(&self, id: &str) -> bool {
        let review = self.review_step();
        review.is_some_and(|review| self.fixes(&review) == Some(id))
    }

    /// The agent that would be sent what this check, and the other, have found.
    pub fn findings_to(&self, id: &str) -> Option<&str> {
        let all = self.found_with(id).ok()?;
        let open = self.book.open().next().is_some();
        if !all.iter().any(|id| open || !self.is_review(id)) {
            return None;
        }
        let agent = self.scheme.agent_of(self.fixes(id)?, &self.agents)?;
        Some(&agent.name)
    }

    pub(super) fn send_findings(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let all = self.found_with(id)?;
        let code = self.fixes(id).ok_or("No step before it writes code")?;
        let code = code.to_string();
        let review = match all.iter().any(|id| self.is_review(id)) {
            true => self.book.send(),
            false => Vec::new(),
        };
        let mut results = all.iter().filter_map(|id| self.steps[id].result.as_ref());
        let check = results.find_map(|result| match result {
            StepResult::TestCheck(check) => Some(check),
            _ => None,
        });
        if check.is_none() && review.is_empty() {
            return Err("Nothing is left to send".into());
        }
        let findings = Owed::Findings(prompts::findings(check, &review));
        let s = self.step_mut(&code)?;
        s.start_counting_again();
        s.owe(findings);
        self.resume(&code, now, actions);
        Ok(())
    }

    pub(super) fn accept_findings(&mut self, id: &str, now: i64) -> Result<(), String> {
        for id in self.found_with(id)? {
            let s = self.step_mut(&id)?;
            s.accepted = true;
            s.finish(now);
        }
        Ok(())
    }

    /// The findings a new chat of this step has to answer, and knows nothing of.
    pub(super) fn unanswered(&self, id: &str) -> Option<Owed> {
        let mut sent = self.book.findings.clone();
        sent.retain(|f| f.stand == Stand::Sent);
        let some = !sent.is_empty() && self.fixes_reviewed(id);
        some.then(|| Owed::Findings(prompts::findings(None, &sent)))
    }

    // ---- the review ----

    pub(super) fn review_began(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let step = self.scheme.step(id);
        if !step.is_some_and(|s| self.is_review(id) && self.can_start(s)) {
            return Err(format!("The step `{id}` cannot start now"));
        }
        let s = self.step_mut(id)?;
        s.forget_check();
        s.started_at.get_or_insert(now);
        s.set(PipeState::Working, None);
        s.live.turn_since = Some(now);
        s.live.stage = None;
        s.check += 1;
        s.live.checking = true;
        let (step, check) = (id.to_string(), s.check);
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
                self.commits = commits;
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

    pub(super) fn skip_review(&mut self, id: &str, now: i64) -> Result<(), String> {
        let commits = self.commits.clone();
        let review = self.is_review(id);
        let s = self.step_mut(id)?;
        let fails = matches!(s.why, Some(Why::NoRevmux | Why::Failed { .. }));
        if !review || s.state != PipeState::NeedsYou || !fails {
            return Err(format!("The step `{id}` is no review that has failed"));
        }
        s.forget_check();
        s.checked = commits;
        s.skipped = true;
        s.finish(now);
        Ok(())
    }

    pub(super) fn settle_disputes(
        &mut self,
        fix: &[u32],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let id = self.review_step().ok_or("The pipeline has no review")?;
        self.found_with(&id)?;
        if self.book.open().next().is_some() {
            return Err("First decide about the findings that are not disputed".into());
        }
        self.book.settle_disputes(fix)?;
        if !fix.is_empty() {
            return self.send_findings(&id, now, actions);
        }
        self.conclude(&id, now, actions);
        Ok(())
    }
}
