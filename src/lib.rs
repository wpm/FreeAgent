//! Free Agent: self-directed agents that talk by sending asynchronous messages.
//!
//! A run has one [`Environment`] and many [`Agent`]s. Agents never share
//! state; they know each other by name only and act on the world solely by
//! [`Context::send`]. An agent acts on its own initiative by sending messages
//! to itself (thoughts). Each agent has one queue, holding received messages
//! and thoughts together. The environment takes from every agent's queue in
//! one loop, with many handler calls in flight at once, and
//! writes every send and delivery to a JSONL log. A run ends only when
//! someone calls stop.

//!
//! The data these share with other programs, such as the desktop app's
//! front end, lives in `free-agent-types`; it is re-exported here.

mod agent;
mod environment;
mod log;
pub mod scenarios;

pub use agent::{Agent, Context};
pub use environment::Environment;
pub use free_agent_types::{AgentConfig, Config, Event, Message};
