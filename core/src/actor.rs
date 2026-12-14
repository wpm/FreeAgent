//! Actors and the [`Context`] their handlers act through.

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

use crate::log::Logger;
use crate::{Event, Message};

/// An actor: given one message, it may send any number of messages.
///
/// The environment may call `handle` many times at once for the same actor,
/// for received messages and thoughts alike, in no guaranteed order. The
/// calls are concurrent but not parallel: they all run on one thread,
/// taking turns at each `.await`. Any history, or any notion of a message
/// having gone stale, is the actor's own business.
///
/// By convention an actor that needs mutable state keeps it all in one
/// field of its own struct (the type that implements `Actor`), such as a
/// single `state: RefCell<S>` field, borrowed briefly and never across an
/// `.await`. [`Context`] holds none of it.
#[async_trait(?Send)]
pub trait Actor {
    /// Handle one `message`, received or a thought, acting through `ctx`.
    ///
    /// # Errors
    ///
    /// An error stops the run: the environment logs it as an
    /// [`Event::Error`] and [`Environment::start`](crate::Environment::start)
    /// returns it.
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()>;
}

/// Passed to every [`Actor::handle`] call: the actor's name, plus the
/// framework services it acts through ([`send`](Self::send),
/// [`think`](Self::think), [`think_after`](Self::think_after),
/// [`log`](Self::log) and [`stop`](Self::stop)).
///
/// The actor's own state lives in the actor struct, not here. A context is
/// passed in rather than stored in the actor because it needs the run's
/// table of mailboxes, which exists only once every actor has been built
/// and the environment has started. Keeping it out of the actor also leaves
/// the actor struct holding only what the actor itself knows.
///
/// Each actor has one context for the whole run, which every handler call
/// borrows, so its message counter is shared by all of that actor's calls
/// in flight and message ids never repeat.
pub struct Context<'run> {
    /// This actor's place in the run, which is how a timer finds it again.
    index: usize,
    name: String,
    sent: Cell<u64>,
    run: &'run RunServices,
}

/// An actor's one queue. Received messages and thoughts wait in it
/// together, in the order they were sent; each still says which it is
/// ([`Message::is_thought`]).
pub(crate) type Mailbox = UnboundedSender<Message>;

/// A thought waiting for its time: when `due` comes, the environment puts
/// `payload` on actor `actor`'s queue as a thought.
pub(crate) struct Timer {
    pub(crate) actor: usize,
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

    /// This actor's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sends `payload` to the actor named `to`. Sending to yourself is a
    /// thought: it goes on your own queue, like any message you receive.
    /// After the run has stopped, sending does nothing.
    ///
    /// # Errors
    ///
    /// When there is no actor named `to`, or `payload` cannot be
    /// serialized.
    pub fn send(&self, to: &str, payload: impl Serialize) -> anyhow::Result<()> {
        let Some(mailbox) = self.run.mailboxes.get(to) else {
            bail!("{} sent to unknown actor {to:?}", self.name);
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

    /// Puts `payload` on this actor's own queue as a thought.
    ///
    /// # Errors
    ///
    /// When `payload` cannot be serialized.
    pub fn think(&self, payload: impl Serialize) -> anyhow::Result<()> {
        self.send(&self.name, payload)
    }

    /// Puts `payload` on this actor's own queue as a thought once `delay`
    /// has passed, unless the run stops first. The delay counts from this
    /// call. A timer cannot be cancelled: an actor that no longer wants one
    /// recognizes it when it arrives (by a number it put in the payload,
    /// say) and ignores it. After the run has stopped, this does nothing.
    ///
    /// # Errors
    ///
    /// When `payload` cannot be serialized.
    pub fn think_after(&self, delay: Duration, payload: impl Serialize) -> anyhow::Result<()> {
        if self.run.is_stopped() {
            return Ok(());
        }
        let payload = serde_json::to_value(payload)?;
        self.run.logger.event(Event::Timer {
            actor: self.name.clone(),
            delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            payload: payload.clone(),
        });
        // Cannot fail: the loop keeps the receiver as long as the run.
        let _ = self.run.timers.send(Timer {
            actor: self.index,
            due: Instant::now() + delay,
            payload,
        });
        Ok(())
    }

    /// Adds an annotation to the run log. Not an act in the world: no actor
    /// sees it. After the run has stopped, logging does nothing.
    pub fn log(&self, data: impl Serialize) {
        if self.run.is_stopped() {
            return;
        }
        let data = serde_json::to_value(data).unwrap_or_else(|e| Value::String(e.to_string()));
        self.run.logger.event(Event::Log {
            actor: self.name.clone(),
            data,
        });
    }

    /// Stops the run now. Handlers still running are cancelled and
    /// undelivered messages are dropped.
    pub fn stop(&self) {
        self.run.stop(Some(&self.name));
    }
}
