//! The data Free Agent's parts share: the one kind of [`Message`], the
//! [`Event`]s a run reports, and a run's [`Config`].
//!
//! It is plain data, so the desktop app's front end, which runs as wasm32
//! in a webview, can use it too. Running agents is the `free-agent`
//! library's job, which re-exports everything here.

mod config;
mod event;
mod message;

pub use config::{AgentConfig, Config};
pub use event::Event;
pub use message::Message;
