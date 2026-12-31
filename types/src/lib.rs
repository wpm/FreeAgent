//! The data Free Agent's parts share: the one kind of [`Message`], the
//! [`Event`]s a run reports, and a run's [`Config`].
//!
//! It is plain data, so each app's desktop front end, which runs as wasm32
//! in a webview, can use it too. Running actors is the `free-agent`
//! library's job, which re-exports everything here.

mod config;
mod event;
mod message;
mod players;
pub mod social;
mod status;

pub use config::{ActorConfig, ActorSettings, BuiltIn, Config};
pub use event::Event;
pub use message::Message;
pub use players::{Block, Blocks, Dealt, PlayersConfig};
pub use status::Status;
