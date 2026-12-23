//! The mode of each chat as jirmux last had it, with the transcript byte
//! before which recorded modes are older: Claude Code records a mode only
//! with the next message.

use serde::{Deserialize, Serialize};

use super::store::JsonMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedMode {
    pub mode: String,
    pub before_plan: String,
    /// Modes the transcript records past this byte are newer.
    pub since: u64,
    /// Whether the chat is an agent's, for when its record in `AgentChats` is
    /// lost or cannot be read. `None`: saved before there were agents.
    #[serde(default)]
    pub agent: Option<bool>,
}

/// Best effort: a mode not saved is the transcript's after a restart.
pub type ModeStore = JsonMap<SavedMode>;
