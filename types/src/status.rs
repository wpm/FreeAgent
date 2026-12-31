//! How a game stands, for a front end to show while it runs.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a game stands: a few words of its own, such as `Turn 2 · Night`,
/// and when what they name ends. An actor that runs a game logs one as its
/// data's `status` whenever it changes, and each replaces the one before.
///
/// A front end shows it without knowing the game:
///
/// ```
/// # use free_agent_types::Status;
/// # use serde_json::json;
/// let data = json!({ "status": { "text": "Turn 2 · Night", "ends_in_ms": 120_000 } });
/// assert_eq!(Status::read(&data).unwrap().text, "Turn 2 · Night");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Where the game is.
    pub text: String,
    /// How long that can last from when it is logged, in milliseconds.
    /// Absent when it has no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_in_ms: Option<u64>,
}

impl Status {
    /// The status `text`, which lasts `ends_in` at the most if that is
    /// given.
    pub fn new(text: impl Into<String>, ends_in: Option<Duration>) -> Self {
        Status {
            text: text.into(),
            ends_in_ms: ends_in.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
        }
    }

    /// The status in a `log` event's `data`, if it has one.
    pub fn read(data: &Value) -> Option<Self> {
        Self::deserialize(data.get("status")?).ok()
    }
}
