//! The run log: one JSON object per line.

use std::cell::RefCell;
use std::io::{self, BufWriter, Write};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::Message;

/// What the log records. Every line also carries `time` and `run`. It
/// deserializes too, for a front end that receives events from elsewhere.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The program started the environment.
    Start,
    /// An agent sent a message (to a peer, or to itself as a thought).
    Send { message: Message },
    /// An agent set a timer: `payload` will become one of its thoughts
    /// after `delay_ms` milliseconds, unless the run stops first.
    Timer {
        agent: String,
        delay_ms: u64,
        payload: Value,
    },
    /// The environment handed a message to its recipient's handler.
    Deliver { agent: String, id: String },
    /// An agent's own annotation.
    Log { agent: String, data: Value },
    /// A handler failed; the run stops with this error.
    Error {
        agent: String,
        id: String,
        error: String,
    },
    /// The run stopped, by an agent or (`by` absent) from outside.
    Stop {
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}

#[derive(Serialize)]
struct Line<'a> {
    time: String,
    run: Uuid,
    #[serde(flatten)]
    event: &'a Event,
}

/// Something that watches a run's events as they happen, such as a front
/// end showing the messages. It sees every event, whether or not the log
/// could be written.
pub(crate) type Observer = Box<dyn Fn(&Event)>;

/// Writes events as they happen, on the run's one thread. The first write
/// error is kept, later events are dropped, and [`finish`](Self::finish)
/// reports it.
pub(crate) struct Logger {
    run: Uuid,
    out: RefCell<BufWriter<Box<dyn Write>>>,
    failed: RefCell<Option<io::Error>>,
    observers: Vec<Observer>,
}

impl Logger {
    pub(crate) fn new(run: Uuid, out: Box<dyn Write>) -> Self {
        Logger {
            run,
            out: RefCell::new(BufWriter::new(out)),
            failed: RefCell::new(None),
            observers: Vec::new(),
        }
    }

    pub(crate) fn observe(&mut self, observer: Observer) {
        self.observers.push(observer);
    }

    pub(crate) fn event(&self, event: Event) {
        for observer in &self.observers {
            observer(&event);
        }
        if self.failed.borrow().is_some() {
            return;
        }
        let line = Line {
            time: humantime::format_rfc3339_micros(now()).to_string(),
            run: self.run,
            event: &event,
        };
        let mut out = self.out.borrow_mut();
        let written = serde_json::to_writer(&mut *out, &line)
            .map_err(io::Error::from)
            .and_then(|()| out.write_all(b"\n"));
        if let Err(e) = written {
            *self.failed.borrow_mut() = Some(e);
        }
    }

    /// Flushes the log, reporting the first error writing it.
    pub(crate) fn finish(self) -> io::Result<()> {
        match self.failed.into_inner() {
            Some(e) => Err(e),
            None => self.out.into_inner().flush(),
        }
    }
}

/// The time now. `std`'s clock panics in the browser, so read the
/// platform's and express it as a `std` time, which formats anywhere.
fn now() -> std::time::SystemTime {
    let since_epoch = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    UNIX_EPOCH + since_epoch
}
