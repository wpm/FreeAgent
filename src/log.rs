//! The run log: one JSON object per line, written by its own thread so that
//! agents never wait on the disk.

use std::io::Write;
use std::thread::JoinHandle;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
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

enum Command {
    Write(String, Event),
    Close,
}

#[derive(Clone)]
pub(crate) struct Logger {
    tx: UnboundedSender<Command>,
}

impl Logger {
    pub(crate) fn event(&self, event: Event) {
        let time = humantime::format_rfc3339_micros(std::time::SystemTime::now()).to_string();
        // After close, events are dropped: the run is over.
        let _ = self.tx.send(Command::Write(time, event));
    }

    /// Stops the writer after everything logged so far.
    pub(crate) fn close(&self) {
        let _ = self.tx.send(Command::Close);
    }
}

/// Starts the writer thread, which ends once it has written and flushed
/// everything logged before [`Logger::close`].
pub(crate) fn spawn(
    run: Uuid,
    mut out: Box<dyn Write + Send>,
) -> (Logger, JoinHandle<std::io::Result<()>>) {
    let (tx, mut rx) = unbounded_channel();
    let thread = std::thread::spawn(move || {
        while let Some(Command::Write(time, event)) = rx.blocking_recv() {
            let line = Line {
                time,
                run,
                event: &event,
            };
            serde_json::to_writer(&mut out, &line)?;
            out.write_all(b"\n")?;
        }
        out.flush()
    });
    (Logger { tx }, thread)
}
