//! The model and effort of a chat: what the user chose, what its process runs,
//! and the requests that switch it. Claude Code's own settings are never
//! written.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use super::feed::{Reply, str_of};
use super::process;
use super::store::JsonMap;

/// `None`: not chosen, or not known.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, TS)]
#[ts(export)]
pub struct ModelChoice {
    /// An alias such as `opus`, or a full id.
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl ModelChoice {
    /// What is missing here is taken from `other`.
    pub fn or(self, other: ModelChoice) -> ModelChoice {
        ModelChoice {
            model: self.model.or(other.model),
            effort: self.effort.or(other.effort),
        }
    }

    /// Both may become arguments of `claude`.
    pub fn is_valid(&self) -> bool {
        [&self.model, &self.effort]
            .into_iter()
            .flatten()
            .all(|s| !s.is_empty() && !s.starts_with('-') && !s.contains(char::is_whitespace))
    }
}

/// What the chat's context holds.
#[derive(Serialize, Clone, Debug, PartialEq, TS)]
#[ts(export)]
pub struct ContextUse {
    #[ts(type = "number")]
    pub tokens: u64,
    /// Known once a turn ended here.
    #[ts(type = "number | null")]
    pub window: Option<u64>,
}

/// The size of a model's context window.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Window {
    /// Its full id.
    pub model: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SavedModel {
    pub choice: ModelChoice,
    pub window: Option<Window>,
    /// Models the transcript records past this byte are newer.
    pub since: u64,
}

pub type ModelStore = JsonMap<SavedModel>;

/// A switch Claude Code has not answered yet.
struct Asked {
    /// Starts with `model:` or `effort:`.
    id: String,
    value: String,
}

/// What an answer brought.
#[derive(Default)]
pub struct Answered {
    pub error: Option<String>,
    /// To be sent to the process.
    pub next: Vec<Value>,
    /// What the context holds.
    pub tokens: Option<u64>,
}

/// Methods that return requests leave sending them to the caller.
#[derive(Default)]
pub struct ModelState {
    kept: SavedModel,
    /// Chosen during a turn; only what was chosen then.
    pending: Option<ModelChoice>,
    /// What the process runs, once it told.
    live: Option<ModelChoice>,
    /// The last choice the process took: a refused one goes back to it.
    taken: ModelChoice,
    asked: Vec<Asked>,
    /// Counts the choices: what was asked before one is out of date.
    choices: u64,
}

impl ModelState {
    pub fn load(kept: SavedModel) -> Self {
        ModelState {
            kept,
            ..Default::default()
        }
    }

    /// What to keep on disk.
    pub fn saved(&self) -> SavedModel {
        SavedModel {
            choice: self.wanted(),
            ..self.kept.clone()
        }
    }

    /// What the next process is started with.
    pub fn choice(&self) -> &ModelChoice {
        &self.kept.choice
    }

    fn wanted(&self) -> ModelChoice {
        let pending = self.pending.clone().unwrap_or_default();
        pending.or(self.kept.choice.clone())
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn window(&self) -> Option<u64> {
        self.kept.window.as_ref().map(|w| w.size)
    }

    /// A model is on its way.
    fn is_switching(&self) -> bool {
        self.asked.iter().any(|a| a.id.starts_with("model:"))
    }

    /// What answers now, or will after this turn. `reply` is the last answer
    /// in the feed.
    pub fn shown(&self, reply: &Reply) -> ModelChoice {
        let choice = self.kept.choice.clone();
        let now = match self.live.clone() {
            // Not told yet: the alias the user chose.
            Some(live) if self.is_switching() => choice.or(live),
            Some(live) => live.or(choice),
            None => choice.or(ModelChoice {
                model: reply.model.clone(),
                effort: reply.effort.clone(),
            }),
        };
        self.pending.clone().unwrap_or_default().or(now)
    }

    /// What `want` leaves out stays as it is. Waits for `turn_ended` when
    /// `in_turn`; `running`: there is a process to switch.
    pub fn choose(&mut self, want: ModelChoice, in_turn: bool, running: bool) -> Vec<Value> {
        if in_turn {
            self.pending = Some(want.or(self.pending.take().unwrap_or_default()));
            if self.wanted() == self.kept.choice {
                // Back to what it was.
                self.pending = None;
            }
            return Vec::new();
        }
        self.switch(want.or(self.wanted()), running)
    }

    pub fn turn_ended(&mut self, running: bool) -> Vec<Value> {
        if !self.is_pending() {
            return Vec::new();
        }
        let want = self.wanted();
        self.pending = None;
        self.switch(want, running)
    }

    fn switch(&mut self, want: ModelChoice, running: bool) -> Vec<Value> {
        let old = std::mem::replace(&mut self.kept.choice, want.clone());
        self.choices += 1;
        let mut out = Vec::new();
        if !running {
            if want.model != old.model {
                self.kept.window = None;
            }
            return out;
        }
        if want.effort != old.effort
            && let Some(effort) = &want.effort
        {
            let id = format!("effort:{}", uuid::Uuid::new_v4());
            out.push(process::set_effort(&id, effort));
            self.asked.push(Asked {
                id,
                value: effort.clone(),
            });
            if let Some(live) = &mut self.live {
                live.effort = want.effort.clone();
            }
        }
        if want.model != old.model
            && let Some(model) = &want.model
        {
            let id = format!("model:{}", uuid::Uuid::new_v4());
            out.push(process::set_model(&id, model));
            self.asked.push(Asked {
                id,
                value: model.clone(),
            });
        }
        out
    }

    /// Asks what the process runs. `ours`: only a choice made here may have
    /// changed it. While it switches it would tell the old model.
    fn ask(&self, ours: bool) -> Option<Value> {
        let who = if ours { "ours" } else { "any" };
        let id = format!("settings:{who}:{}", self.choices);
        (!self.is_switching()).then(|| process::ask(&id, "get_settings"))
    }

    /// A process was started with `choice`.
    pub fn started(&mut self) -> Option<Value> {
        self.taken = self.kept.choice.clone();
        self.ask(true)
    }

    /// A turn may have changed the context, and the model by `/model`.
    pub fn after_turn(&self) -> Vec<Value> {
        let context = process::context_usage("context");
        self.ask(false).into_iter().chain([context]).collect()
    }

    /// The process is gone.
    pub fn stopped(&mut self) {
        if self.is_switching() {
            // Nobody will tell the new model's.
            self.kept.window = None;
        }
        self.live = None;
        self.asked.clear();
    }

    /// Takes in the answer to one of the requests above; `r` is its
    /// `response`.
    pub fn answered(&mut self, id: &str, r: &Value) -> Answered {
        let (kind, rest) = id.split_once(':').unwrap_or((id, ""));
        let refused = str_of(r, "subtype") == Some("error");
        let answer = r.get("response").unwrap_or(&Value::Null);
        let mut out = Answered::default();
        match kind {
            "model" | "effort" => {
                let Some(at) = self.asked.iter().position(|a| a.id == id) else {
                    return out;
                };
                let asked = self.asked.remove(at);
                if refused {
                    let why = str_of(r, "error").unwrap_or("The model was refused");
                    out.error = Some(why.into());
                    // What was asked before would pass for `/effort`.
                    self.choices += 1;
                } else if let (Some(live), Some(m)) = (&mut self.live, str_of(answer, "model")) {
                    live.model = Some(m.into());
                }
                if kind == "model" && !refused {
                    // During a turn the new one is told only at its end.
                    let model = str_of(answer, "model");
                    self.kept
                        .window
                        .take_if(|w| Some(w.model.as_str()) != model);
                }
                self.switched(&asked, refused);
                if kind == "model" || refused {
                    // Nothing while another model is on its way.
                    out.next.extend(self.ask(true));
                }
                if kind == "model" && !self.is_switching() {
                    out.next.push(process::context_usage("context"));
                }
            }
            "settings" => {
                if let (Some((who, at)), Some(applied)) =
                    (rest.split_once(':'), answer.get("applied"))
                    && at == self.choices.to_string()
                {
                    self.told(applied, who == "ours");
                }
            }
            "context" => {
                let count = |k: &str| answer.get(k).and_then(Value::as_u64);
                out.tokens = count("totalTokens");
                if let Some(size) = count("rawMaxTokens").or(count("maxTokens")) {
                    let model = str_of(answer, "model").unwrap_or_default().into();
                    self.kept.window = Some(Window { model, size });
                }
            }
            _ => {}
        }
        out
    }

    /// The answer to a switch. The last one of its kind settles the choice:
    /// it is what the process took, in whatever order they were answered.
    fn switched(&mut self, asked: &Asked, refused: bool) {
        let kind = |a: &Asked| a.id.starts_with("model:");
        let is_model = kind(asked);
        let last = !self.asked.iter().any(|a| kind(a) == is_model);
        fn field(c: &mut ModelChoice, is_model: bool) -> &mut Option<String> {
            if is_model {
                &mut c.model
            } else {
                &mut c.effort
            }
        }
        if !refused {
            *field(&mut self.taken, is_model) = Some(asked.value.clone());
        }
        if last {
            let taken = field(&mut self.taken, is_model).clone();
            *field(&mut self.kept.choice, is_model) = taken;
        }
    }

    fn told(&mut self, applied: &Value, ours: bool) {
        let now = ModelChoice {
            model: str_of(applied, "model").map(String::from),
            effort: str_of(applied, "effort").map(String::from),
        };
        if let (Some(live), false) = (&self.live, ours) {
            // `/model` or `/effort` typed as a message.
            if live.model != now.model {
                self.kept.choice.model = now.model.clone();
                self.taken.model = now.model.clone();
            }
            if live.effort != now.effort {
                self.kept.choice.effort = now.effort.clone();
                self.taken.effort = now.effort.clone();
            }
        }
        self.live = Some(now);
    }

    /// What the transcript holds up to byte `len` is older than the choice.
    pub fn settle(&mut self, len: u64) {
        self.kept.since = len;
    }

    /// The transcript was read: a model used elsewhere since the choice is
    /// taken over. `len` is the transcript's length.
    pub fn adopt(&mut self, reply: &Reply, len: u64) {
        if self.kept.since > len {
            // Written anew.
            self.kept.since = 0;
        }
        if reply.at > self.kept.since && reply.model.is_some() {
            self.kept.choice = ModelChoice {
                model: reply.model.clone(),
                effort: reply.effort.clone(),
            };
            self.kept.since = reply.at;
            // The old window says nothing about another model.
            self.kept
                .window
                .take_if(|w| Some(&w.model) != reply.model.as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pick(model: &str, effort: &str) -> ModelChoice {
        ModelChoice {
            model: Some(model.into()),
            effort: Some(effort.into()),
        }
    }

    fn applied(model: &str, effort: &str) -> Value {
        json!({"subtype":"success","response":{"applied":{"model":model,"effort":effort}}})
    }

    #[test]
    fn late_answers_do_not_undo_a_choice() {
        let mut m = ModelState::default();
        let shown = |m: &ModelState| m.shown(&Reply::default());
        m.answered("settings:ours:0", &applied("m-old", "low"));
        assert_eq!(shown(&m), pick("m-old", "low"));
        let first = m.choose(pick("bad", "low"), false, true);
        // Asked now, it would tell the old model.
        assert!(m.ask(false).is_none());
        let second = m.choose(pick("new", "low"), false, true);
        assert_eq!(shown(&m), pick("new", "low"));
        m.answered("settings:any:0", &applied("m-old", "max"));
        let refused = json!({"subtype":"error","error":"no"});
        let out = m.answered(
            first.last().unwrap()["request_id"].as_str().unwrap(),
            &refused,
        );
        assert_eq!((out.error.as_deref(), out.next.len()), (Some("no"), 0));
        assert_eq!(*m.choice(), pick("new", "low"));
        let id = second.last().unwrap()["request_id"].as_str().unwrap();
        let ok = json!({"subtype":"success","response":{"model":"m-new"}});
        assert_eq!(m.answered(id, &ok).next.len(), 2);
        assert_eq!(shown(&m), pick("m-new", "low"));
        assert_eq!(*m.choice(), pick("new", "low"));
    }

    fn id(requests: &[Value], n: usize) -> &str {
        requests[n]["request_id"].as_str().unwrap()
    }

    #[test]
    fn refused_choices_go_back_to_what_was_taken() {
        let refused = json!({"subtype":"error","error":"no"});
        let ok = json!({"subtype":"success"});
        let mut m = ModelState::default();
        m.choose(pick("a", "low"), false, false);
        m.started();
        let first = m.choose(pick("bad1", "bad1"), false, true);
        let second = m.choose(pick("bad2", "max"), false, true);
        // Chosen in the next turn, on top of the model that will be refused.
        let high = ModelChoice {
            model: None,
            effort: Some("high".into()),
        };
        m.choose(high, true, true);
        m.answered(id(&second, 0), &ok);
        m.answered(id(&first, 0), &refused);
        m.answered(id(&first, 1), &refused);
        assert_eq!(*m.choice(), pick("bad2", "max"));
        m.answered(id(&second, 1), &refused);
        assert_eq!(*m.choice(), pick("a", "max"));
        assert_eq!(m.saved().choice, pick("a", "high"));
    }

    #[test]
    fn the_choice_is_what_the_process_took_in_any_order() {
        let refused = json!({"subtype":"error","error":"no"});
        let ok = json!({"subtype":"success"});
        // The picks, and the order of their answers.
        for (picks, order) in [
            (vec!["good", "bad"], vec![1, 0]),
            (vec!["bad", "good", "bad"], vec![0, 1, 2]),
        ] {
            let mut m = ModelState::default();
            m.choose(pick("a", "low"), false, false);
            m.started();
            let asked: Vec<_> = picks
                .iter()
                .map(|p| m.choose(pick(p, "low"), false, true))
                .collect();
            // In the next turn, before the answers.
            let high = ModelChoice {
                model: None,
                effort: Some("high".into()),
            };
            m.choose(high, true, true);
            for i in order {
                let answer = if picks[i] == "bad" { &refused } else { &ok };
                m.answered(id(&asked[i], 0), answer);
            }
            assert_eq!(*m.choice(), pick("good", "low"));
            assert_eq!(m.saved().choice, pick("good", "high"));
        }
    }

    #[test]
    fn a_refused_effort_leaves_no_choice() {
        let mut m = ModelState::default();
        m.started();
        m.answered("settings:ours:0", &applied("m", "medium"));
        let effort = ModelChoice {
            model: None,
            effort: Some("odd".into()),
        };
        m.choose(effort, true, true);
        let asked = m.turn_ended(true);
        let settings = m.after_turn();
        let refused = json!({"subtype":"error","error":"no"});
        m.answered(id(&asked, 0), &refused);
        m.answered(id(&settings, 0), &applied("m", "medium"));
        assert_eq!(*m.choice(), ModelChoice::default());
    }

    #[test]
    fn the_window_belongs_to_its_model() {
        let context = json!({"response":{"totalTokens":5,"rawMaxTokens":1000,"model":"m-a"}});
        let mut m = ModelState::default();
        assert_eq!(m.answered("context", &context).tokens, Some(5));
        let reply = |model: &str, at| Reply {
            model: Some(model.into()),
            at,
            ..Default::default()
        };
        m.adopt(&reply("m-a", 1), 9);
        assert_eq!(m.window(), Some(1000));
        m.adopt(&reply("m-b", 2), 9);
        assert_eq!(m.window(), None);
        m.answered("context", &context);
        m.choose(pick("c", "low"), false, false);
        assert_eq!(m.window(), None);
        // The process took it, but did not tell its window yet.
        m.answered("context", &context);
        let asked = m.choose(pick("b", "low"), false, true);
        assert_eq!(m.window(), Some(1000));
        let ok = json!({"subtype":"success","response":{"model":"m-b"}});
        m.answered(id(&asked, 0), &ok);
        assert_eq!(m.window(), None);
        // The process ends before it took the model.
        m.answered("context", &context);
        m.choose(pick("d", "low"), false, true);
        m.stopped();
        assert_eq!(m.window(), None);
    }

    #[test]
    fn a_choice_before_the_process_told_is_kept_as_it_is() {
        let mut m = ModelState::default();
        let effort = ModelChoice {
            model: None,
            effort: Some("max".into()),
        };
        m.choose(effort.clone(), false, true);
        m.answered("settings:any:1", &applied("m-default", "max"));
        assert_eq!(*m.choice(), effort);
    }
}
