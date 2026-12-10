use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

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
///
/// Each agent has one context for the whole run. Every handler call borrows
/// it, so its message counter is shared by all of that agent's calls in
/// flight and message ids never repeat.
pub struct Context {
    name: String,
    sent: AtomicU64,
    shared: Arc<Shared>,
}

pub(crate) struct Mailbox {
    pub(crate) received: UnboundedSender<Message>,
    pub(crate) thoughts: UnboundedSender<Message>,
}

/// What every agent's context reaches: one per run.
pub(crate) struct Shared {
    pub(crate) mailboxes: HashMap<String, Mailbox>,
    pub(crate) logger: Logger,
    pub(crate) stop: CancellationToken,
    /// Whether the run has stopped. Logging while holding it for reading,
    /// and stopping while holding it for writing, puts the `stop` event
    /// after every other event in the log.
    stopped: RwLock<bool>,
}

impl Shared {
    pub(crate) fn new(mailboxes: HashMap<String, Mailbox>, logger: Logger) -> Self {
        Shared {
            mailboxes,
            logger,
            stop: CancellationToken::new(),
            stopped: RwLock::new(false),
        }
    }

    /// Runs `f` unless the run has stopped; the run cannot stop meanwhile.
    pub(crate) fn while_running<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let stopped = self.stopped.read().unwrap_or_else(|e| e.into_inner());
        (!*stopped).then(f)
    }

    /// Stops the run once; later calls do nothing.
    pub(crate) fn stop(&self, by: Option<&str>) {
        let mut stopped = self.stopped.write().unwrap_or_else(|e| e.into_inner());
        if !*stopped {
            *stopped = true;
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
            name: name.to_owned(),
            sent: AtomicU64::new(0),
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
        let Some(mailbox) = self.shared.mailboxes.get(to) else {
            bail!("{} sent to unknown agent {to:?}", self.name);
        };
        let payload = serde_json::to_value(payload)?;
        self.shared.while_running(|| {
            let n = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
            let message = Message {
                id: format!("{}/{n}", self.name),
                from: self.name.clone(),
                to: to.to_owned(),
                payload,
            };
            self.shared.logger.event(Event::Send {
                message: message.clone(),
            });
            let queue = if message.is_thought() {
                &mailbox.thoughts
            } else {
                &mailbox.received
            };
            // Cannot fail: the queues live as long as the run.
            let _ = queue.send(message);
        });
        Ok(())
    }

    /// Puts `payload` on this agent's own thought queue.
    pub fn think(&self, payload: impl Serialize) -> anyhow::Result<()> {
        self.send(&self.name, payload)
    }

    /// Adds an annotation to the run log. Not an act in the world: no agent
    /// sees it. After the run has stopped, logging does nothing.
    pub fn log(&self, data: impl Serialize) {
        let data = serde_json::to_value(data).unwrap_or_else(|e| Value::String(e.to_string()));
        self.shared.while_running(|| {
            self.shared.logger.event(Event::Log {
                agent: self.name.clone(),
                data,
            })
        });
    }

    /// Stops the run now. Handlers still running are cancelled and
    /// undelivered messages are dropped.
    pub fn stop(&self) {
        self.shared.stop(Some(&self.name));
    }
}
