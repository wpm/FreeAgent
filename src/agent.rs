use std::cell::Cell;
use std::collections::HashMap;
use std::time::Duration;

use anyhow::bail;
use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;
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
/// [`think`](Self::think), [`think_after`](Self::think_after),
/// [`log`](Self::log) and [`stop`](Self::stop)).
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
    /// This agent's place in the run, which is how a timer finds it again.
    index: usize,
    name: String,
    sent: Cell<u64>,
    run: &'run RunServices,
}

/// An agent's one queue. Received messages and thoughts wait in it
/// together, in the order they were sent; each still says which it is
/// ([`Message::is_thought`]).
pub(crate) type Mailbox = UnboundedSender<Message>;

/// A thought waiting for its time: when `due` comes, the environment puts
/// `payload` on agent `agent`'s queue as a thought.
pub(crate) struct Timer {
    pub(crate) agent: usize,
    pub(crate) due: Instant,
    pub(crate) payload: Value,
}

/// What every context in a run reaches. The run owns it; contexts borrow it.
pub(crate) struct RunServices {
    pub(crate) mailboxes: HashMap<String, Mailbox>,
    pub(crate) logger: Logger,
    /// Where [`Context::think_after`] sends new timers, for the
    /// environment's loop to keep until they are due.
    pub(crate) timers: UnboundedSender<Timer>,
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
    pub(crate) fn new(index: usize, name: &str, run: &'run RunServices) -> Self {
        Context {
            index,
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
    /// thought: it goes on your own queue, like any message you receive. After the run has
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
        // Cannot fail: the queues live as long as the run.
        let _ = mailbox.send(message);
        Ok(())
    }

    /// Puts `payload` on this agent's own queue as a thought.
    pub fn think(&self, payload: impl Serialize) -> anyhow::Result<()> {
        self.send(&self.name, payload)
    }

    /// Puts `payload` on this agent's own queue as a thought once `delay`
    /// has passed, unless the run stops first. The delay counts from this
    /// call. A timer cannot be cancelled: an agent that no longer wants one
    /// recognizes it when it arrives (by a number it put in the payload,
    /// say) and ignores it. After the run has stopped, this does nothing.
    pub fn think_after(&self, delay: Duration, payload: impl Serialize) -> anyhow::Result<()> {
        if self.run.is_stopped() {
            return Ok(());
        }
        let payload = serde_json::to_value(payload)?;
        self.run.logger.event(Event::Timer {
            agent: self.name.clone(),
            delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            payload: payload.clone(),
        });
        // Cannot fail: the loop keeps the receiver as long as the run.
        let _ = self.run.timers.send(Timer {
            agent: self.index,
            due: Instant::now() + delay,
            payload,
        });
        Ok(())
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
