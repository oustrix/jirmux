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

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SavedModel {
    pub choice: ModelChoice,
    /// The size of the context window.
    pub window: Option<u64>,
    /// Models the transcript records past this byte are newer.
    pub since: u64,
}

pub type ModelStore = JsonMap<SavedModel>;

/// A `set_model` Claude Code has not answered yet.
struct Switching {
    request_id: String,
    /// The choice to go back to when it is refused.
    back: Option<String>,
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
    /// Chosen during a turn.
    pending: Option<ModelChoice>,
    /// What the process runs, once it told.
    live: Option<ModelChoice>,
    switching: Option<Switching>,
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
            choice: self.wanted().clone(),
            ..self.kept.clone()
        }
    }

    /// What the next process is started with.
    pub fn choice(&self) -> &ModelChoice {
        &self.kept.choice
    }

    fn wanted(&self) -> &ModelChoice {
        self.pending.as_ref().unwrap_or(&self.kept.choice)
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn window(&self) -> Option<u64> {
        self.kept.window
    }

    /// What answers now, or will after this turn. `reply` is the last answer
    /// in the feed.
    pub fn shown(&self, reply: &Reply) -> ModelChoice {
        let choice = self.kept.choice.clone();
        let now = match self.live.clone() {
            // Not told yet: the alias the user chose.
            Some(live) if self.switching.is_some() => choice.or(live),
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
        let want = want.or(self.wanted().clone());
        if in_turn {
            self.pending = (self.kept.choice != want).then_some(want);
            return Vec::new();
        }
        self.switch(want, running)
    }

    pub fn turn_ended(&mut self, running: bool) -> Vec<Value> {
        match self.pending.take() {
            Some(want) => self.switch(want, running),
            None => Vec::new(),
        }
    }

    fn switch(&mut self, want: ModelChoice, running: bool) -> Vec<Value> {
        let old = std::mem::replace(&mut self.kept.choice, want.clone());
        self.choices += 1;
        let mut out = Vec::new();
        if !running {
            return out;
        }
        if want.effort != old.effort
            && let Some(effort) = &want.effort
        {
            let id = format!("effort:{}", uuid::Uuid::new_v4());
            out.push(process::set_effort(&id, effort));
            if let Some(live) = &mut self.live {
                live.effort = want.effort.clone();
            }
        }
        if want.model != old.model
            && let Some(model) = &want.model
        {
            let request_id = format!("model:{}", uuid::Uuid::new_v4());
            out.push(process::set_model(&request_id, model));
            self.switching = Some(Switching {
                request_id,
                back: old.model,
            });
        }
        out
    }

    /// Asks what the process runs. `ours`: only a choice made here may have
    /// changed it. While it switches it would tell the old model.
    fn ask(&self, ours: bool) -> Option<Value> {
        let who = if ours { "ours" } else { "any" };
        let id = format!("settings:{who}:{}", self.choices);
        self.switching
            .is_none()
            .then(|| process::ask(&id, "get_settings"))
    }

    pub fn started(&self) -> Option<Value> {
        self.ask(true)
    }

    /// A turn may have changed the context, and the model by `/model`.
    pub fn after_turn(&self) -> Vec<Value> {
        let context = process::context_usage("context");
        self.ask(false).into_iter().chain([context]).collect()
    }

    /// The process is gone.
    pub fn stopped(&mut self) {
        self.live = None;
        self.switching = None;
    }

    /// Takes in the answer to one of the requests above; `r` is its
    /// `response`.
    pub fn answered(&mut self, id: &str, r: &Value) -> Answered {
        let (kind, rest) = id.split_once(':').unwrap_or((id, ""));
        let refused = str_of(r, "subtype") == Some("error");
        let answer = r.get("response").unwrap_or(&Value::Null);
        let mut out = Answered::default();
        if refused && ["model", "effort"].contains(&kind) {
            let why = str_of(r, "error").unwrap_or("The model was refused");
            out.error = Some(why.into());
        }
        match kind {
            "model" => {
                // A later choice waits for its own answer.
                let Some(s) = self.switching.take_if(|s| s.request_id == id) else {
                    return out;
                };
                if refused {
                    self.kept.choice.model = s.back;
                } else if let Some(live) = &mut self.live {
                    let told = str_of(answer, "model").map(String::from);
                    live.model = told.or(self.kept.choice.model.clone());
                }
                out.next.extend(self.ask(true));
                out.next.push(process::context_usage("context"));
            }
            "effort" if refused => {
                self.kept.choice.effort = None;
                out.next.extend(self.ask(true));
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
                self.kept.window = count("rawMaxTokens")
                    .or(count("maxTokens"))
                    .or(self.kept.window);
            }
            _ => {}
        }
        out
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
            }
            if live.effort != now.effort {
                self.kept.choice.effort = now.effort.clone();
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
