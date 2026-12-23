//! Free Agent: self-directed actors that talk by sending asynchronous messages.
//!
//! A run has one [`Environment`] and many [`Actor`]s. Actors never share
//! state; they know each other by name only and act on the world solely by
//! [`Context::send`], to a set of actors or to everyone. An actor acts on its own initiative by sending messages
//! to itself (thoughts). Each actor has one queue, holding received messages
//! and thoughts together. The environment takes from every actor's queue in
//! one loop, with many handler calls in flight at once, and
//! writes every send and delivery to a JSONL log. A run ends only when
//! someone calls stop.
//!
//! What kinds of actor exist is up to the program running them: an app
//! hands [`Environment::from_config`] a function that builds an actor from
//! the kind its configuration names and its settings, merged with the
//! settings all actors share.
//!
//! The [`llm`] module provides the `llm` kind: an actor that is a prompt,
//! acting through tools its model calls. Choosing an LLM for an actor is
//! the `model-discovery` crate; the [`models`] module holds Free Agent's
//! settings for it.
//!
//! # Example
//!
//! An echo actor that answers every message with its own payload, and a
//! greeter that starts with one thought, sends it, and stops the run on the
//! answer:
//!
//! ```
//! use async_trait::async_trait;
//! use free_agent::{Actor, Context, Environment, Message, to};
//! use serde_json::json;
//!
//! struct Echo;
//!
//! #[async_trait(?Send)]
//! impl Actor for Echo {
//!     async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
//!         ctx.send(to(&message.from), message.payload)
//!     }
//! }
//!
//! struct Greeter;
//!
//! #[async_trait(?Send)]
//! impl Actor for Greeter {
//!     async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
//!         if message.is_thought() {
//!             ctx.send(to("echo"), message.payload)
//!         } else {
//!             ctx.stop();
//!             Ok(())
//!         }
//!     }
//! }
//!
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> anyhow::Result<()> {
//! let mut env = Environment::new(std::io::sink());
//! env.add("echo", Box::new(Echo), vec![])?;
//! env.add("greeter", Box::new(Greeter), vec![json!("hello")])?;
//! env.start(std::future::pending()).await?;
//! # Ok(())
//! # }
//! ```
//!
//! [`LoggedRun`] reads a run back from its log.
//!
//! The data these share with other programs, such as the desktop app's
//! front end, lives in `free-agent-types`; it is re-exported here.

mod actor;
mod environment;
pub mod llm;
mod log;
pub mod models;

pub use actor::{Actor, Context, to};
pub use environment::{ActorSpec, Environment};
pub use free_agent_types::{ActorConfig, ActorSettings, Config, Event, Message};
pub use log::LoggedRun;
