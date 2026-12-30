//! What the process of a chat says, and its end.

use super::*;

impl Manager {
    pub(super) fn fail(&self, c: &mut Chat, e: ChatError) {
        c.error = Some(e);
        c.end_turn(Phase::Failed);
        let items = self.end_process(c);
        self.push(c, items);
    }

    pub(super) fn on_line(&self, c: &mut Chat, v: &Value) {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let before = c.meta();
        let mut items = Vec::new();
        if c.owes_more() {
            // For `quiet_for`: also what changes nothing on screen.
            c.active = Instant::now();
        }
        c.note_ties(v);
        c.note_commands(v);
        match kind {
            "control_request" => items.extend(self.on_request(c, v)),
            "control_cancel_request" => {
                let id = v.get("request_id").and_then(Value::as_str);
                if let Some(i) = c.pending.iter().position(|p| Some(&*p.request_id) == id) {
                    let p = c.pending.remove(i);
                    items.extend(c.feed.resolve(&p.item_id, None));
                }
            }
            "control_response" => {
                let r = v.get("response").unwrap_or(&Value::Null);
                let text = |k: &str| r.get(k).and_then(Value::as_str);
                if text("subtype") == Some("error")
                    && let Some(old) = text("request_id").and_then(|i| i.strip_prefix("mode:"))
                {
                    if !c.read_only() {
                        c.mode = old.split(':').next().unwrap_or(DEFAULT_MODE).into();
                    }
                    let why = text("error").unwrap_or("The mode was refused");
                    c.error = Some(ChatError::new("error", why));
                } else if let Some(id) = text("request_id") {
                    let answered = c.model.answered(id, r);
                    c.tell(answered.next);
                    if let Some(tokens) = answered.tokens {
                        c.feed.reply.tokens = Some(tokens);
                    }
                    if let Some(why) = answered.error {
                        c.error = Some(ChatError::new("error", why));
                    }
                }
                if text("request_id").is_some_and(|i| i.starts_with("stop:")) {
                    c.interrupting = false;
                }
                if let Some(id) = text("request_id").and_then(|i| i.strip_prefix("cancel:")) {
                    if r.pointer("/response/cancelled") == Some(&Value::Bool(true)) {
                        c.give_back(id);
                    } else if let Some(asked) = c.taking_back.remove(id) {
                        let _ = asked.send(false);
                    }
                }
            }
            "rate_limit_event" => {
                if let Some(limits) = account::event_limits(v) {
                    self.host.limits(limits);
                }
                c.limit = account::rejected(v).or(c.limit.take());
            }
            "result" => {
                let picked = c.model.is_pending();
                let stops_all = c.stops_all;
                items.extend(self.on_result(c, v));
                if stops_all && c.agent.is_some() && c.background {
                    // The interrupt has ended the turn alone.
                    items.extend(self.end_process(c));
                    c.end_turn(Phase::Idle);
                }
                if picked {
                    // The turn's answers are older than the choice.
                    let len = self.transcript_len(c);
                    c.model.settle(len);
                }
                c.tell(c.model.after_turn());
            }
            "command_lifecycle" => {
                let text = |k: &str| v.get(k).and_then(Value::as_str);
                match (text("state"), text("command_uuid")) {
                    (Some("started"), Some(id)) => items.extend(c.take(id)),
                    (Some("cancelled"), Some(id)) => c.give_back(id),
                    (Some("queued"), Some(id)) => {
                        if let Some(l) = c.last.as_mut().filter(|l| l.uuid == id) {
                            l.queued = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                if kind == "system"
                    && let Some(m) = v.get("permissionMode").and_then(Value::as_str)
                    && v.get("subtype").and_then(Value::as_str) == Some("status")
                {
                    c.enter_mode(ui_mode(m));
                }
                // Claude may go on by itself, e.g. when a background command ends.
                let starts = v.pointer("/event/type").and_then(Value::as_str);
                if starts == Some("message_start") {
                    c.begin_turn();
                }
                items.extend(c.feed.apply(v, Instant::now()));
            }
        }
        if !items.is_empty() || c.meta() != before {
            self.push(c, items);
        }
        self.tell_turn(c);
    }

    fn on_request(&self, c: &mut Chat, v: &Value) -> Option<Item> {
        let request_id = v.get("request_id")?.as_str()?.to_string();
        let r = v.get("request")?;
        let text = |k: &str| r.get(k).and_then(Value::as_str);
        if text("subtype") != Some("can_use_tool") {
            // Unanswered, it would hang the turn.
            if let Some(p) = &c.process {
                let _ = p.send(&process::refuse(&request_id));
            }
            return None;
        }
        let input = r.get("input").cloned().unwrap_or(Value::Null);
        // Nothing may widen what a chat that only reads may do.
        let suggested = r.get("permission_suggestions").filter(|_| !c.read_only());
        let rules = process::chat_rules(suggested);
        let item = c.feed.open_request(
            text("tool_use_id").unwrap_or(&request_id),
            text("tool_name").unwrap_or("a tool"),
            &input,
            text("description"),
            process::rule_texts(&rules),
        );
        let asks = match &item {
            Item::Request { request, .. } => match request {
                Request::Permission { .. } => Ask::Permission,
                Request::Questions { .. } => Ask::Question,
                Request::Plan { .. } => Ask::Plan,
            },
            _ => Ask::Permission,
        };
        c.pending.push(Pending {
            request_id,
            item_id: item.id().to_string(),
            asks,
            input,
            by_agent: text("agent_id").is_some(),
            rules,
            told: false,
        });
        Some(item)
    }

    fn on_result(&self, c: &mut Chat, v: &Value) -> Vec<Item> {
        let failed = v.get("is_error").and_then(Value::as_bool) == Some(true) && !c.stopping;
        // A stop ends everything. Otherwise requests of background agents
        // stay open: Claude still waits for them.
        let closed = if c.stopping {
            c.close_requests()
        } else {
            Vec::new()
        };
        // Claude had the messages of this turn, written down or not.
        c.earlier.clear();
        // One it never said it read may still be lost, as when it could not
        // resume the chat.
        c.last.take_if(|l| l.read);
        let text = |k: &str| v.get(k).and_then(Value::as_str);
        let answer = text("result").unwrap_or_default();
        let (read, written) = v.get("usage").map_or((0, 0), usage);
        let tokens = read + written;
        if !failed {
            c.stale = false;
            c.end_turn_with(Phase::Finished, answer, tokens);
            return closed;
        }
        let mut e = ChatError::new(
            "error",
            text("result")
                .filter(|t| !t.is_empty())
                .or(text("subtype"))
                .unwrap_or("Claude Code reported an error"),
        );
        if text("api_error") == Some("no_credential") {
            e.code = "auth".into();
            c.stale = true;
        } else if let Some(Rejected { resets_at, kind }) = c.limit.clone() {
            e.code = "limit".into();
            e.resets_at = resets_at;
            e.limit = kind;
        }
        c.error = Some(e);
        c.end_turn_with(Phase::Failed, answer, tokens);
        closed
    }

    pub(super) fn on_exit(&self, c: &mut Chat, stderr: Option<String>) {
        // The next turn was to bring the news; now it will not come.
        let untold = c.how_ended().filter(|_| c.goes_on() && c.agent.is_none());
        let died = died(stderr.unwrap_or_else(|| "claude exited".into()));
        let items = self.end_process(c);
        if c.phase == Phase::Turn && !c.stopping {
            c.error = Some(died.clone());
            c.end_turn(Phase::Failed);
        } else if c.phase != Phase::Failed {
            c.end_turn(Phase::Idle);
        }
        if untold.is_some() && c.unseen.is_none() {
            c.unseen = untold;
            c.told = false;
        }
        // From here on others may record modes and models.
        self.settle(c);
        self.push(c, items);
        self.tell_no_turn(c, Some(died));
    }
}
