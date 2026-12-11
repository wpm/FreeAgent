use std::fmt;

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

/// One line for people to read: `asker → adder: [2,3]`, or for a thought
/// `asker (thought): {"numbers":[2,3],"to":"adder"}`. The payload is
/// written as compact JSON.
impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_thought() {
            write!(f, "{} (thought): {}", self.from, self.payload)
        } else {
            write!(f, "{} → {}: {}", self.from, self.to, self.payload)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Message;

    fn message(from: &str, to: &str, payload: serde_json::Value) -> Message {
        Message {
            id: format!("{from}/1"),
            from: from.into(),
            to: to.into(),
            payload,
        }
    }

    #[test]
    fn displays() {
        assert_eq!(
            message("asker", "adder", json!([2, 3])).to_string(),
            "asker → adder: [2,3]"
        );
        assert_eq!(
            message("asker", "asker", json!({"to": "adder"})).to_string(),
            r#"asker (thought): {"to":"adder"}"#
        );
    }
}
