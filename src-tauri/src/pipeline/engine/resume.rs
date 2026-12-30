//! Going on after a pause, a failure, a restart or a new analysis.

use super::*;

impl Run {
    pub(super) fn go_on(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
        self.paused = false;
        self.left_board = false;
        for id in self.ids(StepRun::stands) {
            self.step_mut(&id)?.start_counting_again();
            self.resume(&id, now, actions);
        }
        Ok(())
    }

    /// Tells a step what it is owed, or else to go on, as soon as it may.
    pub(super) fn resume(&mut self, id: &str, now: i64, actions: &mut Vec<Action>) {
        let (led_to, holds) = (self.led_to(id), self.holds(id));
        let itself = self.runs_itself(id);
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if itself {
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

    /// `settle` goes on from here.
    pub(super) fn open_again(&mut self) {
        let approval = self.approval_step().map(|s| s.id.clone());
        if let Some(s) = approval.and_then(|id| self.steps.get_mut(&id)) {
            s.set(PipeState::Waiting, None);
        }
    }

    pub(super) fn retry(
        &mut self,
        id: &str,
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        let (review, itself) = (self.is_review(id), self.runs_itself(id));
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
        if !itself && (s.chat.is_none() || s.why == Some(Why::ChatDeleted)) {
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
    pub(super) fn restarted(&mut self, now: i64, actions: &mut Vec<Action>) {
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
            // start, as it costs much. A command costs nothing.
            let again = review && std::mem::replace(&mut s.restarted, true);
            if uses_places || self.paused || again {
                s.set(PipeState::Interrupted, Some(Why::Restarted));
            } else {
                self.resume(&id, now, actions);
            }
        }
    }

    pub(super) fn analysis_redone(&mut self, at: i64, actions: &mut Vec<Action>) {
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
