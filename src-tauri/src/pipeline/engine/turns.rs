//! The turns of the agents' chats: what they are told, and what their answers mean.

use super::*;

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

impl Run {
    /// Why the result cannot be taken, though its form is right.
    fn fault(&self, id: &str, result: &StepResult) -> Option<String> {
        match result {
            StepResult::TestPlan(plan) => evidence::plan_fault(plan, self.approved.as_ref()?),
            StepResult::TestCheck(check) => {
                let agent = self.scheme.agent_of(id, &self.agents)?;
                let (plan, ran) = (self.test_plan()?, &self.steps.get(id)?.ran);
                evidence::check_fault(check, plan, ran, &self.places, &agent.commands)
            }
            StepResult::StandCheck(check) => check.fault(self.stand_plan()?, &self.places),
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
            StepResult::Code { answers, .. } if self.fixes_found(id) => {
                self.book.fault(answers, |repo| self.owns(id, repo))
            }
            _ => None,
        }
    }

    /// Sends what is owed and not on its way, in the middle of a turn too.
    pub(super) fn tell(&mut self, id: &str, actions: &mut Vec<Action>) {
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
    pub(super) fn user_said(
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

    pub(super) fn turn_started(
        &mut self,
        chat: &str,
        turn: u64,
        now: i64,
        actions: &mut Vec<Action>,
    ) {
        let Some((id, _)) = self.step_of(chat) else {
            return;
        };
        let (reopens, led_to) = (self.ends_on_commits(&id), self.led_to(&id));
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

    pub(super) fn turn_ended(&mut self, end: TurnEnd, now: i64, actions: &mut Vec<Action>) {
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
                    && !self.agent_checks(&id)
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
    pub(super) fn try_again(
        &mut self,
        id: &str,
        message: String,
        now: i64,
        actions: &mut Vec<Action>,
    ) {
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        if s.retried {
            return s.need(id, Why::Failed { message }, actions);
        }
        s.retried = true;
        self.resume(id, now, actions);
    }

    pub(super) fn failed(&mut self, id: &str, e: ChatError, now: i64, actions: &mut Vec<Action>) {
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
    pub(super) fn answered(&mut self, id: &str, block: Block, now: i64, actions: &mut Vec<Action>) {
        let on_commits = self.ends_on_commits(id);
        let (awaits_plan, holds) = (self.awaits_plan(id), self.holds(id));
        let kind = self.result_kind(id);
        let taken = match &block {
            Block::NeedsRepos(repos) => self.not_free(id, repos),
            _ => Vec::new(),
        };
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
                    Some(
                        ResultKind::Research
                            | ResultKind::TestPlan
                            | ResultKind::TestCheck
                            | ResultKind::StandPlan
                            | ResultKind::StandCheck
                    )
                ) =>
            {
                let message = format!("The result cannot be taken: {e}");
                return s.need(id, Why::Failed { message }, actions);
            }
            Block::Bad(_) => return s.need(id, Why::NoBlock, actions),
            Block::NeedsRepos(_) if !taken.is_empty() => {
                // More than a remark of the user's: it has to report again.
                s.reopened = false;
                if s.bad_blocks >= SEND_BACK {
                    return s.need(id, Why::Question, actions);
                }
                s.bad_blocks += 1;
                s.owe(Owed::ReposTaken(taken));
                return self.resume(id, now, actions);
            }
            Block::NeedsRepos(repos) => {
                // As above.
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
        } else if on_commits {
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
    pub(super) fn discussed(&mut self, id: &str, block: Block, actions: &mut Vec<Action>) {
        // One that ends on commits does not stay done: this end came alone.
        if self.ends_on_commits(id) {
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
        if let (StepResult::StandCheck(check), Some(plan)) = (&mut result, self.stand_plan()) {
            check.compare(plan);
        }
        if let StepResult::Solution(solution) = &mut result {
            self.drop_parts(solution);
        }
        let Some(s) = self.steps.get_mut(id) else {
            return;
        };
        let last = s.result.replace(result.clone());
        let made_at = s.last_turn;
        // Not known to hold until the commits were looked at.
        s.checked.clear();
        s.accepted = false;
        s.skipped = false;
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
                if self.fixes_found(id) {
                    let (scheme, book) = (&self.scheme, &mut self.book);
                    book.answer(&answers, |repo| parts::owns(scheme, id, repo));
                }
                return;
            }
            StepResult::StandPlan(plan) => {
                if last != Some(StepResult::StandPlan(plan)) {
                    self.book.forget_stand();
                    self.plan_changed(ResultKind::StandCheck, actions);
                }
                return;
            }
            StepResult::TestPlan(plan) => {
                let last = match last {
                    Some(StepResult::TestPlan(last)) => Some(last),
                    _ => None,
                };
                if last.as_ref() != Some(&plan) {
                    self.deliver_plan(id, last.as_ref(), &plan, actions);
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

    /// The step that has to do without it now, unless that was known.
    pub(super) fn chat_gone(&mut self, chat: &str, now: i64) -> Option<String> {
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
    pub(super) fn not_taken(
        &mut self,
        chat: &str,
        e: ChatError,
        now: i64,
        actions: &mut Vec<Action>,
    ) {
        let Some((id, s)) = self.step_of(chat) else {
            return;
        };
        if s.state == PipeState::Working {
            self.failed(&id, e, now, actions);
        }
    }
}
