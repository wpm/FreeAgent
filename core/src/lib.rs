//! Free Agent: self-directed actors that talk by sending asynchronous messages.
//!
//! An [`Episode`] is one run of many [`Actor`]s. Actors never share
//! state; they know each other by name only and act on the world solely by
//! [`Context::send`], to a set of actors or to everyone. An actor acts on its own initiative by sending messages
//! to itself (thoughts). Each actor has one queue, holding received messages
//! and thoughts together. The episode takes from every actor's queue in
//! one loop, with many handler calls in flight at once, and
//! writes every send and delivery to a JSONL log. A run ends only when
//! someone calls stop.
//!
//! What kinds of actor exist is up to the program running them: an app
//! hands [`Episode::from_config`] a function that builds an actor from
//! the kind its configuration names and its settings, merged with the
//! settings all actors share. A game whose actors have roles gives the
//! number of players in its configuration, and each episode deals the roles
//! at random (see [`players`]).
//!
//! The [`llm`] module provides the `llm` kind: an actor that is a prompt,
//! acting through tools its model calls. Choosing an LLM for an actor is
//! the `model-discovery` crate; the [`models`] module holds Free Agent's
//! settings for it.
//!
//! The [`social`] module has the talk and the votes that social games are
//! made of.
//!
//! # Example
//!
//! An echo actor that answers every message with its own payload, and a
//! greeter that starts with one thought, sends it, and stops the run on the
//! answer:
//!
//! ```
//! use async_trait::async_trait;
//! use free_agent::{Actor, Context, Episode, Message, to};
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
//! let mut episode = Episode::new(std::io::sink());
//! episode.add("echo", Box::new(Echo), vec![])?;
//! episode.add("greeter", Box::new(Greeter), vec![json!("hello")])?;
//! episode.start(std::future::pending()).await?;
//! # Ok(())
//! # }
//! ```
//!
//! [`LoggedRun`] reads a run back from its log.
//!
//! The data these share with other programs, such as the desktop app's
//! front end, lives in `free-agent-types`; it is re-exported here.

mod actor;
mod episode;
pub mod llm;
mod log;
pub mod models;
pub mod names;
pub mod players;
pub mod social;

pub use actor::{Actor, Context, to};
pub use episode::{ActorSpec, Episode};
pub use free_agent_types::{
    ActorConfig, ActorSettings, Block, Blocks, BuiltIn, Config, Dealt, Event, Message,
    PlayersConfig, Status,
};
pub use log::LoggedRun;
pub use players::{Deal, NoRoles, Players, Role};

/// The README's example compiles and runs, as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
