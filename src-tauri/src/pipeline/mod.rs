//! The pipeline of agents that takes a task from its analysis to a reviewed
//! branch.

pub mod agents;
pub mod commands;
pub mod engine;
mod evidence;
pub mod factory;
// The engine keeps the book from the next commits on.
#[cfg_attr(not(test), expect(dead_code))]
mod findings;
pub mod inbox;
#[cfg(test)]
mod live;
pub mod places;
pub mod prompts;
pub mod result;
#[cfg_attr(not(test), expect(dead_code))]
mod revmux;
pub mod runner;
pub mod scheme;
pub mod store;
mod stored;
