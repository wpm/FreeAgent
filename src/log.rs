//! The run log: one JSON object per line.

use std::cell::RefCell;
use std::io::{self, BufWriter, Write};
use std::time::SystemTime;

use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::Message;

/// What the log records. Every line also carries `time` and `run`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The program started the environment.
    Start,
    /// An agent sent a message (to a peer, or to itself as a thought).
    Send { message: Message },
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

/// Writes events as they happen, on the run's one thread. The first write
/// error is kept, later events are dropped, and [`finish`](Self::finish)
/// reports it.
pub(crate) struct Logger {
    run: Uuid,
    out: RefCell<BufWriter<Box<dyn Write>>>,
    failed: RefCell<Option<io::Error>>,
}

impl Logger {
    pub(crate) fn new(run: Uuid, out: Box<dyn Write>) -> Self {
        Logger {
            run,
            out: RefCell::new(BufWriter::new(out)),
            failed: RefCell::new(None),
        }
    }

    pub(crate) fn event(&self, event: Event) {
        if self.failed.borrow().is_some() {
            return;
        }
        let line = Line {
            time: humantime::format_rfc3339_micros(SystemTime::now()).to_string(),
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
