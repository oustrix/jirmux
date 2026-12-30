//! Messages to Claude Code: sent, queued and taken back.

use super::*;

/// A message that was sent. `lost`: the process was dying at work and did not take
/// it, which the end of its turn tells like one that was not read.
struct Sending {
    taken: Taken,
    lost: Option<ChatError>,
}

impl Sending {
    /// For the user, who still has the text.
    fn arrived(self) -> Result<(), ChatError> {
        self.lost.map_or(Ok(()), Err)
    }
}

impl Manager {
    /// Starts a turn; while Claude works, the message waits until it reads it.
    pub fn send(self: &Arc<Self>, id: &str, issue: &Issue, text: &str) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        self.send_to(&chat, &mut lock(&chat), issue, text)?
            .arrived()
    }

    /// `send` for the pipeline: a chat that is not known as an agent's would be
    /// started as the user's own, with all that they may do. The end of the turn it
    /// answers with is told in any case, and says whether the message was read.
    pub fn send_to_agent(
        self: &Arc<Self>,
        id: &str,
        issue: &Issue,
        text: &str,
    ) -> Result<Taken, ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        c.check_alive()?;
        if c.agent.is_none() {
            return Err(lost_record());
        }
        let taken = self.send_to(&chat, &mut c, issue, text)?.taken;
        // Only a request is open: no turn runs whose end would tell.
        if c.at_work() && !c.told_start {
            c.promised = true;
            self.tell_turn(&mut c);
        }
        Ok(taken)
    }

    /// Sends the messages Claude Code gave back, in their order.
    pub fn send_held(self: &Arc<Self>, id: &str, issue: &Issue) -> Result<(), ChatError> {
        let chat = self.get(id)?;
        let mut c = lock(&chat);
        while let Some(at) = c.queue.iter().position(|q| q.held) {
            let q = c.queue.remove(at);
            let sent = self.send_to(&chat, &mut c, issue, &q.text);
            if let Err(e) = sent.and_then(Sending::arrived) {
                c.queue.insert(at, q);
                return Err(e);
            }
            if c.phase == Phase::Failed {
                // The chat shows why, and offers to send this one again.
                break;
            }
        }
        Ok(())
    }

    /// Takes a waiting message out of the queue. Fails when Claude has read it.
    pub fn unqueue(&self, id: &str, message: &str) -> Result<(), ChatError> {
        let taken = || ChatError::new("taken", "Claude has already read this message");
        let chat = self.get(id)?;
        let answer = {
            let mut c = lock(&chat);
            let at = c.queue.iter().position(|q| q.id == message);
            let at = at.ok_or_else(taken)?;
            if c.queue[at].held {
                c.queue.remove(at);
                self.push(&mut c, Vec::new());
                return Ok(());
            }
            let p = c.process.as_ref().ok_or_else(taken)?;
            p.send(&process::cancel_message(message))
                .map_err(|e| ChatError::new("died", e))?;
            let (tx, rx) = mpsc::channel();
            c.taking_back.insert(message.to_string(), tx);
            rx
        };
        let given_back = answer.recv_timeout(UNQUEUE_TIMEOUT).or_else(|_| {
            // Whatever comes later is not for this call.
            lock(&chat).taking_back.remove(message);
            answer.try_recv()
        });
        match given_back {
            Ok(true) => Ok(()),
            Ok(false) => Err(taken()),
            Err(_) => Err(ChatError::new(
                "error",
                "Claude Code did not give the message back",
            )),
        }
    }

    fn send_to(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
        issue: &Issue,
        text: &str,
    ) -> Result<Sending, ChatError> {
        c.check_alive()?;
        if self.closed.load(Ordering::SeqCst) {
            // Not `died`, which would be tried again.
            return Err(ChatError::new("quitting", "jirmux is quitting"));
        }
        let text = text.trim();
        if text.is_empty() {
            return Err(ChatError::new("error", "The message is empty"));
        }
        let first = text.split_whitespace().next().unwrap_or("");
        if first
            .strip_prefix('/')
            .is_some_and(|c| NEW_SESSION.contains(&c))
        {
            return Err(ChatError::new(
                "new_chat",
                format!("{first} starts another session: start a new chat instead"),
            ));
        }
        if !self.writable(c) {
            return Err(ChatError::new(
                "folder",
                "The chat's folder has been deleted",
            ));
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        // A start that fails ends the turn before this returns.
        let taken = Taken {
            message: uuid.clone(),
            turn: c.turn,
        };
        if c.at_work() {
            let p = c.process.as_ref();
            let p = p.ok_or_else(|| ChatError::new("busy", "Claude is still working"))?;
            if let Err(e) = p.send(&process::user_message(&uuid, text)) {
                let lost = Some(died(e));
                return Ok(Sending { taken, lost });
            }
            c.queue.push(QueuedMessage {
                id: uuid,
                text: text.into(),
                held: false,
            });
            self.push(c, Vec::new());
            return Ok(Sending { taken, lost: None });
        }
        if c.stale {
            self.end_process(c);
        }
        self.reload(c);
        if let Some(l) = c.last.take_if(|l| !l.read) {
            // Its turn is over, but Claude never said it read it.
            let held = !l.queued;
            c.requeue(vec![l], held);
        }
        // From here on the feed is ahead of the transcript.
        c.read = None;
        c.issue = Some(issue.clone());
        let item = c.feed.put(Item::User {
            id: uuid.clone(),
            text: text.into(),
        });
        c.last = Some(Sent {
            uuid,
            text: text.into(),
            read: false,
            queued: false,
        });
        self.start_turn(chat, c, vec![item]);
        Ok(Sending { taken, lost: None })
    }

    /// Sends `last`, starting the process when there is none.
    fn start_turn(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
        items: Vec<Item>,
    ) {
        // An interrupt sent before the message does not concern its turn.
        c.interrupting = false;
        c.begin_turn();
        self.push(c, items);
        if let Err(e) = self.deliver(chat, c) {
            self.fail(c, e);
        }
    }

    fn deliver(
        self: &Arc<Self>,
        chat: &Arc<Mutex<Chat>>,
        c: &mut MutexGuard<Chat>,
    ) -> Result<(), ChatError> {
        let Some(Sent { uuid, text, .. }) = c.last.clone() else {
            return Ok(());
        };
        let message = process::user_message(&uuid, &text);
        if let Some(p) = &c.process {
            if p.send(&message).is_ok() {
                return Ok(());
            }
            // It died between turns.
            let message = c.last.take();
            self.end_process(c);
            c.last = message;
        }
        let issue = c.issue.clone().unwrap_or_default();
        if c.cwd == self.host.task_dir(&c.key) {
            std::fs::create_dir_all(&c.cwd)
                .map_err(|e| ChatError::new("folder", format!("{}: {e}", c.cwd.display())))?;
        }
        let launch = self.host.launch(&c.id, c.agent.as_ref(), &issue, &c.cwd)?;
        let spec = ChatSpec {
            bin: launch.bin,
            cwd: c.cwd.clone(),
            env: launch.env,
            id: c.id.clone(),
            resume: self.host.transcript(&c.id, &c.cwd).is_some(),
            mode: c.mode.clone(),
            model: c.model.choice().clone(),
            rules: c.rules.clone(),
            context: launch.context,
            agent: launch.agent,
        };
        let cron = spec.resume && uses(&self.transcript_text(c), CRON);
        c.generation += 1;
        let generation = c.generation;
        let (line_to, exit_to) = (
            (Arc::downgrade(self), Arc::downgrade(chat)),
            (Arc::downgrade(self), Arc::downgrade(chat)),
        );
        let p = ChatProcess::spawn(
            spec,
            move |v| {
                if let (Some(m), Some(chat)) = (line_to.0.upgrade(), line_to.1.upgrade()) {
                    let mut c = lock(&chat);
                    if c.generation == generation {
                        m.on_line(&mut c, &v);
                    }
                }
            },
            move |stderr| {
                if let (Some(m), Some(chat)) = (exit_to.0.upgrade(), exit_to.1.upgrade()) {
                    let mut c = lock(&chat);
                    if c.generation == generation {
                        m.on_exit(&mut c, stderr);
                    }
                }
            },
        )
        .map_err(|e| ChatError::new("error", e))?;
        // Before the message: during a turn it may be answered late.
        c.process = Some(p);
        c.scheduled = cron;
        let request = c.model.started();
        c.tell(request);
        let p = c.process.as_ref().expect("just set");
        p.send(&message).map_err(|e| ChatError::new("died", e))?;
        Ok(())
    }
}
