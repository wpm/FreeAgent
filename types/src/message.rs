//! The one kind of message, for peers and thoughts alike.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The one kind of message. A thought is a message an actor sends to itself.
///
/// In the log, `to` is a list of names, or `null` for a broadcast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unique within a run: the sender's name and its own count, e.g. `asker/1`.
    pub id: String,
    /// The sender's name.
    pub from: String,
    /// The recipients' names, or `None` for a broadcast to every actor
    /// but the sender. A thought is sent to the set holding only the
    /// sender's own name.
    pub to: Option<BTreeSet<String>>,
    /// Anything serializable. Actors may deserialize it into their own types.
    pub payload: Value,
}

impl Message {
    /// Whether this is a thought: a message its sender sent to itself
    /// alone.
    pub fn is_thought(&self) -> bool {
        self.to
            .as_ref()
            .is_some_and(|to| to.len() == 1 && to.contains(&self.from))
    }

    /// Whether this is a broadcast: a message to every actor but its
    /// sender.
    pub fn is_broadcast(&self) -> bool {
        self.to.is_none()
    }
}

/// One line for people to read: `asker → adder: [2,3]`, `alice → bob,
/// carol: "hi"`, `host → everyone: "hi"` for a broadcast, or for a thought
/// `asker (thought): {"numbers":[2,3],"to":"adder"}`. The payload is
/// written as compact JSON.
impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_thought() {
            write!(f, "{} (thought): {}", self.from, self.payload)
        } else {
            let to = match &self.to {
                None => "everyone".to_owned(),
                Some(names) => names
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            write!(f, "{} → {to}: {}", self.from, self.payload)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Message;

    fn message(from: &str, to: Option<&[&str]>, payload: serde_json::Value) -> Message {
        Message {
            id: format!("{from}/1"),
            from: from.into(),
            to: to.map(|to| to.iter().map(|&n| n.to_owned()).collect()),
            payload,
        }
    }

    #[test]
    fn displays() {
        assert_eq!(
            message("asker", Some(&["adder"]), json!([2, 3])).to_string(),
            "asker → adder: [2,3]"
        );
        assert_eq!(
            message("alice", Some(&["carol", "bob"]), json!("hi")).to_string(),
            r#"alice → bob, carol: "hi""#
        );
        assert_eq!(
            message("host", None, json!("hi")).to_string(),
            r#"host → everyone: "hi""#
        );
        assert_eq!(
            message("asker", Some(&["asker"]), json!({"to": "adder"})).to_string(),
            r#"asker (thought): {"to":"adder"}"#
        );
    }

    #[test]
    fn knows_thoughts_and_broadcasts() {
        assert!(message("a", Some(&["a"]), json!(1)).is_thought());
        assert!(!message("a", Some(&["b"]), json!(1)).is_thought());
        assert!(!message("a", None, json!(1)).is_thought());
        assert!(message("a", None, json!(1)).is_broadcast());
    }

    #[test]
    fn a_broadcast_is_null_in_json() {
        let json = serde_json::to_value(message("a", None, json!(1))).unwrap();
        assert_eq!(json["to"], json!(null));
        let json = serde_json::to_value(message("a", Some(&["c", "b"]), json!(1))).unwrap();
        assert_eq!(json["to"], json!(["b", "c"]));
    }
}
