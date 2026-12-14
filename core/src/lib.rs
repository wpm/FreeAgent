//! Free Agent: self-directed actors that talk by sending asynchronous messages.
//!
//! A run has one [`Environment`] and many [`Actor`]s. Actors never share
//! state; they know each other by name only and act on the world solely by
//! [`Context::send`]. An actor acts on its own initiative by sending messages
//! to itself (thoughts). Each actor has one queue, holding received messages
//! and thoughts together. The environment takes from every actor's queue in
//! one loop, with many handler calls in flight at once, and
//! writes every send and delivery to a JSONL log. A run ends only when
//! someone calls stop.
//!
//! What kinds of actor exist is up to the program running them: an app
//! hands [`Environment::from_config`] a function that builds an actor from
//! the kind its configuration names.
//!
//! Choosing an LLM for an actor is the `model-discovery` crate; the
//! [`models`] module holds Free Agent's settings for it.
//!
//! The data these share with other programs, such as the desktop app's
//! front end, lives in `free-agent-types`; it is re-exported here.

mod actor;
mod environment;
mod log;
pub mod models;

pub use actor::{Actor, Context};
pub use environment::Environment;
pub use free_agent_types::{ActorConfig, Config, Event, Message};
