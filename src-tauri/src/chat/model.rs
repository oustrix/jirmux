//! The model and effort of each chat as the user chose them in jirmux.
//! Claude Code's own settings are never written.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
