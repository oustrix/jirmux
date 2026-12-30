//! How a run stands: only reads it.

use super::*;

impl Run {
    /// Steps to start, of an agent or a check without one; none while paused.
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

    pub(super) fn is(&self, id: &str, state: PipeState) -> bool {
        self.steps.get(id).is_some_and(|s| s.state == state)
    }

    pub(super) fn can_start(&self, step: &PipeStep) -> bool {
        !self.paused
            && (matches!(step.kind, PipeKind::Agent { .. }) || step.kind.runs_itself())
            && self.steps.get(&step.id).is_some_and(|s| {
                s.state == PipeState::Waiting
                    && s.live.stopping.is_none()
                    && (s.chat.is_none() || s.owes_task())
            })
            && self.led_to(&step.id)
    }

    /// Everything before the step is done: not only its `after`, as a step
    /// further back may have been opened again.
    pub(super) fn led_to(&self, id: &str) -> bool {
        let mut before = self.scheme.ancestors(id).into_iter();
        before.all(|id| self.is(&id, PipeState::Done))
            && !(self.is_check(id) && self.asks_about_data())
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

    pub(super) fn edits(&self, id: &str) -> bool {
        self.scheme.access_of(id, &self.agents) == Some(Access::Edit)
    }

    /// Whether the user has to see first what of its code changes stored data.
    pub fn looks_for_data(&self, id: &str) -> bool {
        self.factory.is_some() && self.edits(id)
    }

    pub(super) fn checks_tests(&self, id: &str) -> bool {
        self.result_kind(id) == Some(ResultKind::TestCheck)
    }

    pub(super) fn checks_stand(&self, id: &str) -> bool {
        self.result_kind(id) == Some(ResultKind::StandCheck)
    }

    /// A check with an agent: what it ends with holds only for the commits it began
    /// with.
    pub(super) fn agent_checks(&self, id: &str) -> bool {
        self.checks_tests(id) || self.checks_stand(id)
    }

    /// Of code that is done.
    pub(super) fn is_check(&self, id: &str) -> bool {
        self.agent_checks(id) || self.runs_itself(id)
    }

    /// The worktrees are looked at when it ends.
    pub(super) fn ends_on_commits(&self, id: &str) -> bool {
        self.uses_places(id) || self.checks_stand(id)
    }

    /// It can leave nothing uncommitted: what there is, the tests beside it made.
    pub fn leaves_no_files(&self, id: &str) -> bool {
        self.checks_stand(id)
    }

    pub(super) fn uses_places(&self, id: &str) -> bool {
        let access = self.scheme.access_of(id, &self.agents);
        access.is_some_and(Access::uses_places)
    }

    pub(super) fn result_kind(&self, id: &str) -> Option<ResultKind> {
        self.scheme.step(id)?.result_kind()
    }

    /// The scheme has at most one that brings a solution, a plan or the check of one.
    pub(super) fn step_with(&self, kind: ResultKind) -> Option<String> {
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

    pub fn stand_plan(&self) -> Option<&StandPlan> {
        match &self.run_with(ResultKind::StandPlan)?.1.result {
            Some(StepResult::StandPlan(plan)) => Some(plan),
            _ => None,
        }
    }

    /// It has begun, and a plan it has to be told is still being made.
    pub(super) fn awaits_plan(&self, id: &str) -> bool {
        let begun = self.steps.get(id).is_some_and(|s| s.chat.is_some());
        let receives = self.scheme.step(id).map_or(&[][..], PipeStep::receives);
        begun && receives.iter().any(|from| !self.is(from, PipeState::Done))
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

    /// In the order of the scheme.
    pub(super) fn ids(&self, wanted: impl Fn(&StepRun) -> bool) -> Vec<String> {
        self.scheme
            .steps
            .iter()
            .filter(|s| self.steps.get(&s.id).is_some_and(&wanted))
            .map(|s| s.id.clone())
            .collect()
    }

    /// What the step waits for.
    pub fn asked_for_repos(&self, id: &str) -> Result<&[WantedRepo], String> {
        match self.steps.get(id).and_then(|s| s.why.as_ref()) {
            Some(Why::Repos { repos }) => Ok(repos),
            _ => Err(format!("The step `{id}` does not ask for a repository")),
        }
    }
}
