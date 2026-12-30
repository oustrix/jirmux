//! One chat: its state between the messages of its process.

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Phase {
    /// No process, or one that has not been asked anything.
    Idle,
    Turn,
    Finished,
    Failed,
}

/// A `can_use_tool` request Claude waits on.
#[derive(Clone)]
pub(super) struct Pending {
    pub(super) request_id: String,
    pub(super) item_id: String,
    pub(super) asks: Ask,
    pub(super) input: Value,
    /// An agent asks, not the chat itself: a denial ends the agent only.
    pub(super) by_agent: bool,
    /// What "Allow in this chat" sends.
    pub(super) rules: Vec<Value>,
    /// The user was told about it, or saw it come.
    pub(super) told: bool,
}

/// A message given to Claude Code that is in the feed.
#[derive(Clone)]
pub(super) struct Sent {
    /// The id of its record.
    pub(super) uuid: String,
    pub(super) text: String,
    /// Until then Claude may be in a turn of its own, which jirmux sees only
    /// once the answer starts.
    pub(super) read: bool,
    /// Claude Code has put it in its queue.
    pub(super) queued: bool,
}

pub(super) struct Read {
    pub(super) stamp: (SystemTime, u64),
    /// The end of the last complete line.
    pub(super) end: u64,
}

pub(super) struct Chat {
    pub(super) id: String,
    pub(super) key: String,
    pub(super) cwd: PathBuf,
    /// Never changes once the chat is in the manager.
    pub(super) agent: Option<AgentChat>,
    /// The host was told of a turn's start and not of its end yet.
    pub(super) told_start: bool,
    /// The number of the turn that runs, or else of the next one.
    pub(super) turn: u64,
    /// What Claude has read in this turn, for the host.
    pub(super) heard: Vec<String>,
    /// The commands of that turn that run now, by the id of the call, and those
    /// that have ended.
    pub(super) running: HashMap<String, String>,
    pub(super) ran: Vec<Ran>,
    /// How that turn ended, until the host is told.
    pub(super) ended: Option<TurnEnd>,
    /// The host was told of an end with `background`, and of nothing since.
    pub(super) awaited: bool,
    /// The turn of a waiting message is to come: the host was told of an end with
    /// `waiting`, or has sent one between two turns, and heard nothing since.
    pub(super) promised: bool,
    /// Known once a message is sent from here.
    pub(super) issue: Option<Issue>,
    pub(super) feed: Feed,
    /// The transcript as `feed` read it; `None` when the feed has more, or
    /// nothing.
    pub(super) read: Option<Read>,
    pub(super) seq: u64,
    pub(super) phase: Phase,
    pub(super) mode: String,
    /// Modes recorded before this byte of the transcript are older than `mode`.
    pub(super) mode_since: u64,
    /// What was last saved of the mode.
    pub(super) saved: Option<SavedMode>,
    pub(super) pending_mode: Option<String>,
    pub(super) model: ModelState,
    /// What was last saved of the model.
    pub(super) saved_model: SavedModel,
    /// What approving a plan returns to.
    pub(super) before_plan: String,
    pub(super) error: Option<ChatError>,
    pub(super) pending: Vec<Pending>,
    /// Sent while Claude worked and not read yet: Claude Code keeps the queue,
    /// this copy outlives its process. And, `held`, what was lost with a
    /// process, or given back.
    pub(super) queue: Vec<QueuedMessage>,
    /// Who waits for a message to be given back, by its id: told `true` when
    /// it was.
    pub(super) taking_back: HashMap<String, mpsc::Sender<bool>>,
    pub(super) process: Option<ChatProcess>,
    /// Tells callbacks of a replaced process apart.
    pub(super) generation: u64,
    pub(super) turns: u64,
    /// The user ended the turn: its failure is not an error.
    pub(super) stopping: bool,
    /// It is a real stop, not a request the user has denied: what runs in the
    /// background ends too.
    pub(super) stops_all: bool,
    /// Claude Code has not answered the interrupt yet: it ends whatever turn
    /// runs by then.
    pub(super) interrupting: bool,
    pub(super) limit: Option<Rejected>,
    /// The last message sent outside a turn, or read from `queue`; until it is
    /// `read` it may be waiting too. `None` once its turn is over.
    pub(super) last: Option<Sent>,
    /// Those Claude read before `last` in the same turn.
    pub(super) earlier: Vec<Sent>,
    /// Commands or agents go on after the turn.
    pub(super) background: bool,
    /// It has a schedule, which lives only in its process.
    pub(super) scheduled: bool,
    /// Allowed in this chat, for its next process.
    pub(super) rules: Vec<String>,
    /// The process does not know that the user has logged in since.
    pub(super) stale: bool,
    /// When something last happened.
    pub(super) active: Instant,
    /// How the last turn ended, until the user looks at the chat.
    pub(super) unseen: Option<ChatState>,
    /// The user was told about `unseen`.
    pub(super) told: bool,
    /// Deleted: whoever still holds it may not start it again.
    pub(super) deleted: bool,
}

/// Claude Code's name of a mode to the UI's; one the UI does not offer
/// becomes the strictest.
pub(super) fn ui_mode(raw: &str) -> &str {
    match raw {
        "auto" | "plan" | "acceptEdits" => raw,
        _ => "manual",
    }
}

impl Chat {
    pub(super) fn new(id: &str, key: &str, cwd: PathBuf, task_dir: &Path) -> Self {
        Chat {
            id: id.into(),
            key: key.into(),
            cwd,
            agent: None,
            told_start: false,
            turn: 1,
            heard: Vec::new(),
            running: HashMap::new(),
            ran: Vec::new(),
            ended: None,
            awaited: false,
            promised: false,
            issue: None,
            feed: Feed::new(task_dir),
            read: None,
            seq: 0,
            phase: Phase::Idle,
            mode: DEFAULT_MODE.into(),
            mode_since: 0,
            saved: None,
            pending_mode: None,
            model: ModelState::default(),
            saved_model: SavedModel::default(),
            before_plan: DEFAULT_MODE.into(),
            error: None,
            pending: Vec::new(),
            queue: Vec::new(),
            taking_back: HashMap::new(),
            process: None,
            generation: 0,
            turns: 0,
            stopping: false,
            stops_all: false,
            interrupting: false,
            limit: None,
            last: None,
            earlier: Vec::new(),
            background: false,
            scheduled: false,
            rules: Vec::new(),
            stale: false,
            active: Instant::now(),
            unseen: None,
            told: false,
            deleted: false,
        }
    }

    /// Makes it a chat of `agent`.
    pub(super) fn assign(&mut self, agent: AgentChat) {
        if agent.access.is_fixed() {
            self.mode = READ_MODE.into();
            self.before_plan = READ_MODE.into();
        }
        self.agent = Some(agent);
    }

    /// What the agent may do is fixed for the chat's whole life.
    pub(super) fn read_only(&self) -> bool {
        let agent = self.agent.as_ref();
        agent.is_some_and(|a| a.access.is_fixed())
    }

    pub(super) fn state(&self) -> ChatState {
        // Background agents may ask outside a turn.
        if !self.pending.is_empty() {
            return ChatState::NeedsYou;
        }
        match self.phase {
            Phase::Turn => ChatState::Working,
            Phase::Failed => ChatState::Failed,
            Phase::Finished => ChatState::Finished,
            Phase::Idle => ChatState::NotRunning,
        }
    }

    /// Claude works or waits for the user.
    pub(super) fn at_work(&self) -> bool {
        self.phase == Phase::Turn || !self.pending.is_empty()
    }

    /// What the chat is called until the index has it.
    pub(super) fn first_message(&self) -> Option<String> {
        let mut sent = self.feed.items().iter().filter_map(|i| match i {
            Item::User { text, .. } => Some(text),
            _ => None,
        });
        let text = sent.next().or(self.queue.first().map(|q| &q.text))?;
        Some(text.chars().take(TITLE_MAX_CHARS).collect())
    }

    /// What the user has to know about.
    pub(super) fn news(&self) -> Option<ChatState> {
        if self.pending.is_empty() {
            self.unseen
        } else {
            Some(ChatState::NeedsYou)
        }
    }

    pub(super) fn meta(&self) -> ChatMeta {
        ChatMeta {
            state: self.state(),
            asks: self.pending.first().map(|p| p.asks),
            unseen: self.unseen.is_some(),
            mode: self.mode.clone(),
            read_only: self.read_only(),
            pending_mode: self.pending_mode.clone(),
            model: self.model.shown(&self.feed.reply),
            model_pending: self.model.is_pending(),
            context: self.feed.reply.tokens.map(|tokens| ContextUse {
                tokens,
                window: self.model.window(),
            }),
            error: self.error.clone(),
            queue: self.queue.clone(),
        }
    }

    /// Something a quit would interrupt or lose.
    pub(super) fn unfinished(&self) -> bool {
        let unread = self.last.as_ref().is_some_and(|l| !l.read);
        self.at_work() || !self.queue.is_empty() || unread
    }

    /// Moves messages from the feed to the front of the queue. `held`: they
    /// did not reach Claude, and wait for the user.
    pub(super) fn requeue(&mut self, messages: Vec<Sent>, held: bool) {
        for m in messages.into_iter().rev() {
            if self.feed.remove(&m.uuid) {
                // Places in the feed have changed: a number left out makes the
                // UI ask for all of it.
                self.seq += 1;
            }
            let (id, text) = (m.uuid, m.text);
            self.queue.insert(0, QueuedMessage { id, text, held });
        }
    }

    /// Claude Code no longer has the message: the user decides what to do
    /// with it, unless they were just taking it back.
    pub(super) fn give_back(&mut self, id: &str) {
        if let Some(l) = self.last.take_if(|l| l.uuid == id && !l.read) {
            self.requeue(vec![l], true);
            return;
        }
        if let Some(asked) = self.taking_back.remove(id) {
            self.queue.retain(|q| q.id != id);
            let _ = asked.send(true);
        } else if let Some(q) = self.queue.iter_mut().find(|q| q.id == id) {
            q.held = true;
        }
    }

    /// Before a denial that ends the turn: else its end would start the waiting
    /// messages. An interrupt cancels them itself.
    pub(super) fn cancel_waiting(&self, p: &ChatProcess) {
        let waiting = self.queue.iter().filter(|q| !q.held).map(|q| &q.id);
        let sent = self.last.iter().filter(|l| !l.read);
        for id in waiting.chain(sent.map(|l| &l.uuid)) {
            let _ = p.send(&process::cancel_message(id));
        }
    }

    /// Claude reads a message, in this turn or as the next one. Returns what
    /// is new in the feed.
    pub(super) fn take(&mut self, id: &str) -> Option<Item> {
        if let Some(l) = self.last.as_mut().filter(|l| l.uuid == id) {
            l.read = true;
            self.begin_turn();
            self.heard.push(id.into());
            return None;
        }
        let at = self.queue.iter().position(|q| q.id == id)?;
        let QueuedMessage { id, text, .. } = self.queue.remove(at);
        if let Some(asked) = self.taking_back.remove(&id) {
            let _ = asked.send(false);
        }
        self.begin_turn();
        self.heard.push(id.clone());
        let read = Sent {
            uuid: id.clone(),
            text: text.clone(),
            read: true,
            queued: false,
        };
        match self.last.replace(read) {
            Some(l) if l.read => self.earlier.push(l),
            // Sent earlier and not read yet, such as a slash command: it goes
            // on waiting.
            Some(l) => self.requeue(vec![l], false),
            None => {}
        }
        Some(self.feed.put(Item::User { id, text }))
    }

    /// Does nothing during a turn.
    pub(super) fn begin_turn(&mut self) {
        if self.phase == Phase::Turn {
            return;
        }
        self.phase = Phase::Turn;
        self.heard.clear();
        self.unseen = None;
        self.limit = None;
        // A stop that is still on its way ends this turn, not the one before.
        self.stopping = self.interrupting;
        self.stops_all = self.interrupting;
        if !self.interrupting {
            self.turns += 1;
        }
        self.error = None;
    }

    pub(super) fn check_alive(&self) -> Result<(), ChatError> {
        if self.deleted {
            return Err(ChatError::new("gone", "Chat not found"));
        }
        Ok(())
    }

    /// Nothing was ever sent, here or elsewhere.
    pub(super) fn is_draft(&self) -> bool {
        self.queue.is_empty() && self.read.is_none() && self.feed.items().is_empty()
    }

    pub(super) fn enter_mode(&mut self, mode: &str) {
        if self.read_only() {
            return;
        }
        if mode == PLAN && self.mode != PLAN {
            self.before_plan = self.mode.clone();
        }
        self.mode = mode.to_string();
    }

    /// Switches the running process, or the next one to start. A waiting
    /// message may have started a turn already; the mode counts from there on.
    pub(super) fn switch_mode(&mut self, mode: &str) {
        if self.mode == mode {
            return;
        }
        if let Some(p) = &self.process {
            // The id carries the way back in case Claude Code refuses.
            let id = format!("mode:{}:{}", self.mode, uuid::Uuid::new_v4());
            let _ = p.send(&process::set_mode(&id, mode));
        }
        self.enter_mode(mode);
    }

    /// To the process, if there is one: a request that is lost is not worth
    /// an error.
    pub(super) fn tell(&self, requests: impl IntoIterator<Item = Value>) {
        if let Some(p) = &self.process {
            for r in requests {
                let _ = p.send(&r);
            }
        }
    }

    /// Closes the requests nobody will answer any more.
    pub(super) fn close_requests(&mut self) -> Vec<Item> {
        let pending = std::mem::take(&mut self.pending);
        pending
            .iter()
            .filter_map(|p| self.feed.resolve(&p.item_id, None))
            .collect()
    }

    /// Ends the process, if any, and closes its requests. Join the handle to
    /// wait until nothing of it is left.
    pub(super) fn drop_process(&mut self) -> (Vec<Item>, Option<JoinHandle<()>>) {
        self.generation += 1;
        self.model.stopped();
        self.interrupting = false;
        self.background = false;
        self.scheduled = false;
        self.stale = false;
        let ending = self.process.take().map(|p| p.end());
        let waiting: Vec<_> = self.queue.iter().map(|q| q.id.clone()).collect();
        for id in waiting {
            self.give_back(&id);
        }
        (self.close_requests(), ending)
    }

    /// The last message is in Claude Code's queue.
    fn last_waits(&self) -> bool {
        self.last.as_ref().is_some_and(|l| l.queued && !l.read)
    }

    /// A waiting message starts the next turn at once.
    pub(super) fn goes_on(&self) -> bool {
        !self.waiting().is_empty()
    }

    /// The messages that start the next turn.
    pub(super) fn waiting(&self) -> Vec<String> {
        let queued = self.queue.iter().filter(|q| !q.held).map(|q| &q.id);
        let last = self.last.iter().filter(|_| self.last_waits());
        queued.chain(last.map(|l| &l.uuid)).cloned().collect()
    }

    /// The number of the turn whose end the host is told now.
    pub(super) fn close_turn(&mut self) -> u64 {
        self.turn += 1;
        self.turn - 1
    }

    /// Whether the chat loses nothing with its process: it is started again
    /// with the next message.
    pub(super) fn rests(&self) -> bool {
        let Some(p) = &self.process else { return false };
        self.phase == Phase::Finished
            && !self.at_work()
            && !self.goes_on()
            && !self.background
            && !self.scheduled
            // Commands left running that Claude Code does not tell about.
            && proc::descendant_groups(p.pid() as i32).is_some_and(|g| g.is_empty())
    }

    /// The host waits for more: the rest of a turn, what comes of the background
    /// work, or the turn of a waiting message.
    pub(super) fn owes_more(&self) -> bool {
        self.phase == Phase::Turn || self.is_awaited() || self.ended.is_some()
    }

    /// Between two turns, the host counts on another one.
    pub(super) fn is_awaited(&self) -> bool {
        self.awaited || self.promised
    }

    /// Takes note of what ends with the process.
    pub(super) fn note_ties(&mut self, v: &Value) {
        match (str_of(v, "type"), str_of(v, "subtype")) {
            (Some("system"), Some("background_tasks_changed")) => {
                let tasks = v.get("tasks").and_then(Value::as_array);
                self.background = tasks.is_some_and(|t| !t.is_empty());
                // When one ends, Claude soon starts a turn about it.
                self.active = Instant::now();
            }
            (Some("assistant"), _) => {
                let blocks = v.pointer("/message/content").and_then(Value::as_array);
                self.scheduled |= blocks
                    .into_iter()
                    .flatten()
                    .any(|b| str_of(b, "name").is_some_and(|n| SCHEDULING.contains(&n)));
            }
            _ => {}
        }
    }

    /// Which commands an agent that runs some has run. One refused has not, and
    /// one that went to the background tells nothing of how it ends.
    pub(super) fn note_commands(&mut self, v: &Value) {
        let runs = self.agent.as_ref().map(|a| a.access) == Some(Access::Commands);
        if !runs || feed::of_subagent(v) {
            return;
        }
        let blocks = v.pointer("/message/content").and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            match str_of(block, "type") {
                Some("tool_use") if str_of(block, "name") == Some("Bash") => {
                    let Some(id) = str_of(block, "id") else {
                        continue;
                    };
                    // Claude Code takes a `cd` to where the shell is already out of
                    // the input, and tells what was asked for beside it.
                    let asked = v.get("wire_tool_inputs").and_then(|w| w.get(id));
                    let command = asked.and_then(|input| str_of(input, "command"));
                    let input = || {
                        block
                            .get("input")
                            .and_then(|input| str_of(input, "command"))
                    };
                    if let Some(command) = command.or_else(input) {
                        self.running.insert(id.into(), command.into());
                    }
                }
                Some("tool_result") => {
                    let id = str_of(block, "tool_use_id").unwrap_or_default();
                    let Some(command) = self.running.remove(id) else {
                        continue;
                    };
                    let failed = feed::flag(block, "is_error");
                    let text = block.get("content").map(plain_text).unwrap_or_default();
                    let ended = match failed {
                        true => text.starts_with("Exit code "),
                        false => v.pointer("/tool_use_result/backgroundTaskId").is_none(),
                    };
                    if ended {
                        let ok = !failed;
                        self.ran.push(Ran { command, ok });
                    }
                }
                _ => {}
            }
        }
    }

    /// Not `state()`: a background agent's request may still be open.
    pub(super) fn how_ended(&self) -> Option<ChatState> {
        match self.phase {
            Phase::Failed => Some(ChatState::Failed),
            Phase::Finished => Some(ChatState::Finished),
            // The end of the process, not of a turn.
            Phase::Idle | Phase::Turn => None,
        }
    }

    pub(super) fn end_turn(&mut self, phase: Phase) {
        self.end_turn_with(phase, "", 0);
    }

    /// `text` and `tokens` are of the turn that ends.
    pub(super) fn end_turn_with(&mut self, phase: Phase, text: &str, tokens: u64) {
        if self.agent.is_some() && self.phase == Phase::Turn {
            let mut read = std::mem::take(&mut self.heard);
            self.running.clear();
            // Claude has answered it, whether it said so or not.
            let answered = |l: &&Sent| phase == Phase::Finished && !l.read && !l.queued;
            read.extend(self.last.iter().filter(answered).map(|l| l.uuid.clone()));
            // Only a good end waits for the next turn.
            let joined = self.ended.take().unwrap_or_default();
            let mut answers = joined.answers;
            answers.push(TurnAnswer {
                text: text.into(),
                read,
                ran: std::mem::take(&mut self.ran),
            });
            // `Idle`: cut off by a stop or a quit.
            let stopped = self.stopping || phase == Phase::Idle;
            let error = self.error.clone().filter(|_| phase == Phase::Failed);
            self.ended = Some(TurnEnd {
                chat: self.id.clone(),
                answers,
                error: error.filter(|_| !stopped),
                stopped,
                tokens: joined.tokens + tokens,
                background: self.background,
                ..TurnEnd::default()
            });
        } else if let Some(held) = &mut self.ended {
            held.stopped |= self.stopping;
        }
        self.phase = phase;
        let how = self.how_ended();
        if how.is_some() {
            // The pipeline tells about its agents' turns itself, and gives
            // back those that are not its own (`unheard`).
            let news = !self.stopping && !self.goes_on() && self.agent.is_none();
            self.unseen = how.filter(|_| news);
            self.told = false;
        }
        self.stopping = false;
        self.stops_all = false;
        if let Some(mode) = self.pending_mode.take() {
            self.switch_mode(&mode);
        }
        let requests = self.model.turn_ended(self.process.is_some());
        self.tell(requests);
    }
}
