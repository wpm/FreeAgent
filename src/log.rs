//! The run log: one JSON object per line.

use std::cell::RefCell;
use std::io::{self, BufWriter, Write};
use std::time::SystemTime;

use serde::Serialize;
use uuid::Uuid;

use crate::Event;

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
