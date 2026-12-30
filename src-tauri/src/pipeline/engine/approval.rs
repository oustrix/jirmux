//! The factory and the approval: who approves a solution, and what comes of a new one.

use super::*;

/// Who a solution waits for.
#[derive(Debug, PartialEq)]
pub(super) enum Approver {
    /// Nobody yet: the pipeline is paused, the task done, or its solution talked
    /// about.
    Later,
    /// jirmux, if the worktrees can be made by rule too.
    Rule,
    /// And why, if the rule says so for the first time.
    User(Option<Hold>),
}

impl Run {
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
    pub(super) fn who_approves(&self) -> Approver {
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
    pub(super) fn end_check(&mut self, version: u32, check: u32) -> bool {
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

    /// Nothing is made for it: the run is ready.
    pub(super) fn accept_research(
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
    pub(super) fn take_on(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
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

    pub(super) fn hand_over(&mut self, now: i64, actions: &mut Vec<Action>) -> Result<(), String> {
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

    /// The first solution, or a later one that is offered.
    pub(super) fn approve(
        &mut self,
        mut solution: Solution,
        places: Vec<Place>,
        picks: &[Pick],
        now: i64,
        actions: &mut Vec<Action>,
    ) -> Result<(), String> {
        self.drop_parts(&mut solution);
        let kept = self.approved.as_ref();
        let kept = kept.map(|old| factory::carried(old, &self.choices, &solution));
        let kept = kept.unwrap_or_default().picks;
        self.choices = factory::choose(&solution, picks, &kept)?;
        let first = self.approved.replace(solution).is_none();
        self.add_places(places);
        self.divide();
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
    pub(super) fn change_decision(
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
    /// One waits for those before it, even when that stops its work: two may not
    /// be at work in the same worktrees. Parts that wait for nobody go on at once. The plans of the
    /// tests and for the stand are made anew too, and with them their checks. Another `read`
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
        self.plan_changed(ResultKind::StandCheck, actions);
        // A plan that was left out and has no chat to be told: it begins in a new one.
        for id in self.ids(|s| s.skipped && s.chat.is_none()) {
            if self.result_kind(&id).is_some_and(ResultKind::is_plan)
                && let Some(s) = self.steps.get_mut(&id)
            {
                s.skipped = false;
                s.set(PipeState::Waiting, None);
            }
        }
        let mut begun = self.ids(|s| s.chat.is_some());
        begun.retain(|id| self.edits(id) || self.result_kind(id).is_some_and(ResultKind::is_plan));
        for id in &begun {
            let before = self.scheme.ancestors(id);
            // A part may be new, and still has to come before this one.
            let first = !before.iter().any(|b| begun.contains(b) || self.is_part(b));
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
            s.owed
                .retain(|o| !matches!(o, Owed::BadBlock(_) | Owed::ReposTaken(_)));
            s.owe(Owed::Solution);
            match (s.state, &s.why) {
                (PipeState::Working, _) if first => self.tell(id, actions),
                (PipeState::Working, _) => {
                    s.stop(id, actions);
                    s.set(PipeState::Waiting, None);
                }
                (PipeState::Interrupted, Some(Why::Limit { .. })) if first => {}
                // `settle` tells it, now or when its turn comes.
                _ => s.set(PipeState::Waiting, None),
            }
        }
    }

    /// One already there keeps the commit it started from.
    pub(super) fn add_places(&mut self, places: Vec<Place>) {
        for place in places {
            match self.places.iter_mut().find(|p| p.repo == place.repo) {
                Some(there) if there.path == place.path => {}
                Some(there) => *there = place,
                None => self.places.push(place),
            }
        }
    }
}
