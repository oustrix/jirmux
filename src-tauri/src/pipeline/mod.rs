//! The pipeline of agents that takes a task from its analysis to a reviewed
//! branch.

pub mod agents;
pub mod command_step;
pub mod commands;
pub mod engine;
mod evidence;
pub mod factory;
mod findings;
pub mod fixing;
pub mod inbox;
#[cfg(test)]
mod live;
mod parts;
pub mod places;
pub mod prompts;
pub mod result;
mod revmux;
pub mod runner;
pub mod scheme;
pub mod stand;
pub mod store;
mod stored;
