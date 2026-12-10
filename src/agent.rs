use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use anyhow::bail;
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::Message;
use crate::log::{Event, Logger};

/// An agent: given one message, it may send any number of messages.
///
/// The environment may call `handle` many times at once for the same agent,
/// for received messages and thoughts alike, in no guaranteed order. Any
/// history, or any notion of a message having gone stale, is the agent's own
/// business. By convention an agent that needs mutable state keeps it all in
/// one field of its own struct (the type that implements `Agent`), such as
/// a single `state: Mutex<S>` field. [`Context`] holds none of it.
#[async_trait]
pub trait Agent: Send + Sync + 'static {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()>;
}

/// Passed to every [`Agent::handle`] call: the agent's name, plus the
/// framework services it acts through ([`send`](Self::send),
/// [`think`](Self::think), [`log`](Self::log) and [`stop`](Self::stop)).
///
/// The agent's own state lives in the agent struct, not here. A context is
/// passed in rather than stored in the agent because it needs the run's
/// table of mailboxes, which exists only once every agent has been built
/// and the environment has started. Keeping it out of the agent also leaves
/// the agent struct holding only what the agent itself knows.
#[derive(Clone)]
pub struct Context {
    name: Arc<str>,
    sent: Arc<AtomicU64>,
    shared: Arc<Shared>,
}

pub(crate) struct Mailbox {
    pub(crate) received: UnboundedSender<Message>,
    pub(crate) thoughts: UnboundedSender<Message>,
}

pub(crate) struct Shared {
    pub(crate) mailboxes: HashMap<String, Mailbox>,
    pub(crate) logger: Logger,
    pub(crate) stop: CancellationToken,
    pub(crate) stopped: AtomicBool,
}

impl Shared {
    /// Stops the run once; later calls do nothing.
    pub(crate) fn stop(&self, by: Option<&str>) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            self.logger.event(Event::Stop {
                by: by.map(str::to_owned),
            });
            self.stop.cancel();
        }
    }
}

impl Context {
    pub(crate) fn new(name: &str, shared: Arc<Shared>) -> Self {
        Context {
            name: name.into(),
            sent: Arc::new(AtomicU64::new(0)),
            shared,
        }
    }

    /// This agent's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sends `payload` to the agent named `to`. Sending to yourself is a
    /// thought: it goes on your own thought queue. After the run has
    /// stopped, sending does nothing.
    pub fn send(&self, to: &str, payload: impl Serialize) -> anyhow::Result<()> {
        if self.shared.stopped.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(mailbox) = self.shared.mailboxes.get(to) else {
            bail!("{} sent to unknown agent {to:?}", self.name);
        };
        let n = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
        let message = Message {
            id: format!("{}/{n}", self.name),
            from: self.name.to_string(),
            to: to.to_owned(),
            payload: serde_json::to_value(payload)?,
        };
        self.shared.logger.event(Event::Send {
            message: message.clone(),
        });
        let queue = if message.is_thought() {
            &mailbox.thoughts
        } else {
            &mailbox.received
        };
        // Fails only once the run has stopped, when messages are dropped.
        let _ = queue.send(message);
        Ok(())
    }

    /// Puts `payload` on this agent's own thought queue.
    pub fn think(&self, payload: impl Serialize) -> anyhow::Result<()> {
        let name = self.name.clone();
        self.send(&name, payload)
    }

    /// Adds an annotation to the run log. Not an act in the world: no agent
    /// sees it.
    pub fn log(&self, data: impl Serialize) {
        let data = serde_json::to_value(data).unwrap_or_else(|e| Value::String(e.to_string()));
        self.shared.logger.event(Event::Log {
            agent: self.name.to_string(),
            data,
        });
    }

    /// Stops the run now. Handlers still running are cancelled and
    /// undelivered messages are dropped.
    pub fn stop(&self) {
        self.shared.stop(Some(&self.name));
    }
}
