//! What a run reports: its log lines and what a front end shows.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Config, Dealt, Message};

/// What happens in a run, as its log records it and a front end shows it.
/// Every log line also carries `time` and `run`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The program started the episode.
    Start {
        /// The configuration the run's actors were built from, enough to
        /// run the same setup again: with the game's rules, and with the
        /// settings it left out as the actors filled them in. Absent when the program added the
        /// actors itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config: Option<Box<Config>>,
        /// What each of the configuration's `players:` was dealt for this
        /// run. Running the configuration again deals afresh.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        deal: Vec<Dealt>,
    },
    /// An actor sent a message: to peers, to everyone, or to itself as a
    /// thought. A [`Deliver`](Self::Deliver) follows for each recipient.
    Send {
        /// The message sent.
        message: Message,
        /// Who it goes to: the names in its `to`, or for a broadcast,
        /// every actor but the sender.
        recipients: BTreeSet<String>,
    },
    /// An actor set a timer: `payload` will become one of its thoughts
    /// after `delay_ms` milliseconds, unless the run stops first.
    Timer {
        /// The actor that set the timer.
        actor: String,
        /// How long until the thought, in milliseconds.
        delay_ms: u64,
        /// The thought to come.
        payload: Value,
    },
    /// The episode handed a message to one recipient's handler.
    Deliver {
        /// The recipient.
        actor: String,
        /// The message's id.
        id: String,
    },
    /// An actor's own annotation.
    Log {
        /// The actor that logged it.
        actor: String,
        /// What it logged.
        data: Value,
    },
    /// A handler failed; the run stops with this error.
    Error {
        /// The actor whose handler failed.
        actor: String,
        /// The id of the message it was handling.
        id: String,
        /// What went wrong.
        error: String,
    },
    /// The run stopped, by an actor or (`by` absent) from outside.
    Stop {
        /// The actor that stopped the run, if one did.
        #[serde(skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}
