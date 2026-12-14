use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Message;

/// What happens in a run, as its log records it and a front end shows it.
/// Every log line also carries `time` and `run`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The program started the environment.
    Start,
    /// An actor sent a message (to a peer, or to itself as a thought).
    Send { message: Message },
    /// An actor set a timer: `payload` will become one of its thoughts
    /// after `delay_ms` milliseconds, unless the run stops first.
    Timer {
        actor: String,
        delay_ms: u64,
        payload: Value,
    },
    /// The environment handed a message to its recipient's handler.
    Deliver { actor: String, id: String },
    /// An actor's own annotation.
    Log { actor: String, data: Value },
    /// A handler failed; the run stops with this error.
    Error {
        actor: String,
        id: String,
        error: String,
    },
    /// The run stopped, by an actor or (`by` absent) from outside.
    Stop {
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}
