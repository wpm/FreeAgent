//! Where each actor's balloons sit and which color they get, from the
//! configuration, and which events are changes in the game.
//!
//! An actor's optional `display` setting decides both:
//!
//! ```yaml
//! actors:
//!   host:  { kind: llm, display: { color: host, side: right } }
//!   alice: { kind: llm, display: { color: player } }
//! ```
//!
//! Actors with the same `color` key share a color; an actor with none has
//! a color of its own. Colors are handed out in name order, one per
//! distinct key. `side` is `left` or `right`; actors without one alternate
//! left and right in name order, starting on the left.

use std::collections::BTreeMap;

use free_agent_types::{Config, Event};
use serde_json::Value;

/// A side of the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Against the left edge.
    Left,
    /// Against the right edge.
    Right,
}

/// Where an actor's balloons sit, and its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    /// The side its balloons sit on.
    pub side: Side,
    /// Its color's number: actors that share a color share a number.
    /// Numbers start at 0 and count distinct colors in name order.
    pub color: usize,
}

/// What decides an actor's color: a key it shares, or its own name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ColorKey<'a> {
    Shared(String),
    Own(&'a str),
}

/// Each actor's placement, by name.
pub fn placements(config: &Config) -> BTreeMap<String, Placement> {
    let mut colors = Vec::new();
    let mut unsided = 0;
    let mut placed = BTreeMap::new();
    for (name, actor) in &config.actors {
        let display = actor.settings.get("display");
        let field = |key: &str| display.and_then(|d| d.get(key));
        let key = match field("color") {
            Some(Value::String(color)) => ColorKey::Shared(color.clone()),
            Some(Value::Null) | None => ColorKey::Own(name),
            Some(other) => ColorKey::Shared(other.to_string()),
        };
        let color = match colors.iter().position(|seen| *seen == key) {
            Some(color) => color,
            None => {
                colors.push(key);
                colors.len() - 1
            }
        };
        let side = match field("side").and_then(Value::as_str) {
            Some("left") => Side::Left,
            Some("right") => Side::Right,
            _ => {
                unsided += 1;
                if unsided % 2 == 1 {
                    Side::Left
                } else {
                    Side::Right
                }
            }
        };
        placed.insert(name.clone(), Placement { side, color });
    }
    placed
}

/// The change in the game an event announces: a `log` event whose data
/// has an `announce` string.
pub fn announcement(event: &Event) -> Option<&str> {
    match event {
        Event::Log { data, .. } => data.get("announce")?.as_str(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn placed(yaml: &str) -> Vec<(String, Side, usize)> {
        placements(&Config::from_yaml(yaml).unwrap())
            .into_iter()
            .map(|(name, p)| (name, p.side, p.color))
            .collect()
    }

    fn row(name: &str, side: Side, color: usize) -> (String, Side, usize) {
        (name.to_string(), side, color)
    }

    #[test]
    fn without_display_each_actor_has_its_own_color_and_the_sides_alternate() {
        assert_eq!(
            placed("actors: { c: { kind: k }, a: { kind: k }, b: { kind: k } }"),
            [
                row("a", Side::Left, 0),
                row("b", Side::Right, 1),
                row("c", Side::Left, 2),
            ]
        );
    }

    #[test]
    fn a_shared_color_key_shares_a_color_and_a_side_is_kept() {
        let yaml = "
actors:
  host: { kind: llm, display: { color: host, side: right } }
  alice: { kind: llm, display: { color: player } }
  bob: { kind: llm, display: { color: player } }
  carol: { kind: llm, display: { color: player } }
";
        assert_eq!(
            placed(yaml),
            [
                row("alice", Side::Left, 0),
                row("bob", Side::Right, 0),
                row("carol", Side::Left, 0),
                row("host", Side::Right, 1),
            ]
        );
    }

    #[test]
    fn a_color_key_named_like_an_actor_is_not_that_actors_color() {
        let yaml = "
actors:
  a: { kind: k, display: { color: b, side: left } }
  b: { kind: k, display: { side: left } }
  c: { kind: k, display: { color: b, side: sideways } }
";
        assert_eq!(
            placed(yaml),
            [
                row("a", Side::Left, 0),
                row("b", Side::Left, 1),
                row("c", Side::Left, 0),
            ]
        );
    }

    #[test]
    fn only_a_log_with_an_announce_string_is_an_announcement() {
        let log = |data| Event::Log {
            actor: "host".into(),
            data,
        };
        assert_eq!(
            announcement(&log(json!({ "announce": "Question 3 of 20.", "n": 3 }))),
            Some("Question 3 of 20.")
        );
        assert_eq!(announcement(&log(json!({ "announce": 3 }))), None);
        assert_eq!(announcement(&log(json!({ "tool_call": {} }))), None);
        assert_eq!(announcement(&log(json!("announce"))), None);
        assert_eq!(announcement(&Event::Start), None);
    }
}
