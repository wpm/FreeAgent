use std::cell::Cell;
use std::collections::HashMap;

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
/// for received messages and thoughts alike, in no guaranteed order. The
/// calls are concurrent but not parallel: they all run on one thread,
/// taking turns at each `.await`. Any history, or any notion of a message
/// having gone stale, is the agent's own business.
///
/// By convention an agent that needs mutable state keeps it all in one
/// field of its own struct (the type that implements `Agent`), such as a
/// single `state: RefCell<S>` field, borrowed briefly and never across an
/// `.await`. [`Context`] holds none of it.
#[async_trait(?Send)]
pub trait Agent {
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
/// Each agent has one context for the whole run, which every handler call
/// borrows, so its message counter is shared by all of that agent's calls
/// in flight and message ids never repeat.
pub struct Context<'run> {
    name: String,
    sent: Cell<u64>,
    run: &'run RunServices,
}

pub(crate) struct Mailbox {
    pub(crate) received: UnboundedSender<Message>,
    pub(crate) thoughts: UnboundedSender<Message>,
}

/// What every context in a run reaches. The run owns it; contexts borrow it.
pub(crate) struct RunServices {
    pub(crate) mailboxes: HashMap<String, Mailbox>,
    pub(crate) logger: Logger,
    pub(crate) stopped: CancellationToken,
}

impl RunServices {
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.is_cancelled()
    }

    /// Stops the run once; later calls do nothing. Everything runs on one
    /// thread, so no event can slip into the log after this one.
    pub(crate) fn stop(&self, by: Option<&str>) {
        if !self.is_stopped() {
            self.logger.event(Event::Stop {
                by: by.map(str::to_owned),
            });
            self.stopped.cancel();
        }
    }
}

impl<'run> Context<'run> {
    pub(crate) fn new(name: &str, run: &'run RunServices) -> Self {
        Context {
            name: name.to_owned(),
            sent: Cell::new(0),
            run,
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
        let Some(mailbox) = self.run.mailboxes.get(to) else {
            bail!("{} sent to unknown agent {to:?}", self.name);
        };
        if self.run.is_stopped() {
            return Ok(());
        }
        let n = self.sent.get() + 1;
        self.sent.set(n);
        let message = Message {
            id: format!("{}/{n}", self.name),
            from: self.name.clone(),
            to: to.to_owned(),
            payload: serde_json::to_value(payload)?,
        };
        self.run.logger.event(Event::Send {
            message: message.clone(),
        });
        let queue = if message.is_thought() {
            &mailbox.thoughts
        } else {
            &mailbox.received
        };
        // Cannot fail: the queues live as long as the run.
        let _ = queue.send(message);
        Ok(())
    }

    /// Puts `payload` on this agent's own thought queue.
    pub fn think(&self, payload: impl Serialize) -> anyhow::Result<()> {
        self.send(&self.name, payload)
    }

    /// Adds an annotation to the run log. Not an act in the world: no agent
    /// sees it. After the run has stopped, logging does nothing.
    pub fn log(&self, data: impl Serialize) {
        if self.run.is_stopped() {
            return;
        }
        let data = serde_json::to_value(data).unwrap_or_else(|e| Value::String(e.to_string()));
        self.run.logger.event(Event::Log {
            agent: self.name.clone(),
            data,
        });
    }

    /// Stops the run now. Handlers still running are cancelled and
    /// undelivered messages are dropped.
    pub fn stop(&self) {
        self.run.stop(Some(&self.name));
    }
}
