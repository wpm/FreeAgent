use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The one kind of message. A thought is a message an agent sends to itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unique within a run: the sender's name and its own count, e.g. `asker/1`.
    pub id: String,
    pub from: String,
    pub to: String,
    /// Anything serializable. Agents may deserialize it into their own types.
    pub payload: Value,
}

impl Message {
    pub fn is_thought(&self) -> bool {
        self.from == self.to
    }
}
