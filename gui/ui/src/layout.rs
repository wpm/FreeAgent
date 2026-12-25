//! Where each actor's balloons sit and which color they get, from the
//! configuration, and which events are changes in the game.
//!
//! An actor's optional `display` setting decides both:
//!
//! ```yaml
//! actors:
//!   host:  { kind: llm, display: { color: blue, side: right } }
//!   alice: { kind: llm }
//! ```
//!
//! `color` is either the name of a [`PALETTE`] color, which the actor then
//! always gets, or any other key, which actors share: actors with the same
//! key share a color. An actor with no `color` has one of its own. Colors
//! not named outright are handed out in name order from the palette,
//! skipping the named ones while any are left. `side` is `left` or `right`;
//! actors without one alternate left and right in name order, starting on
//! the left. The center is for what no actor says: the app's notices and
//! the game's announcements.

use std::collections::BTreeMap;

use free_agent_types::{Config, Event, Message};
use serde_json::Value;

/// The actors' colors, as (name, bubble, text), in the order they are
/// handed out: the primary colors first, then the secondary ones, then a
/// few more. Fixed, so the same configuration looks the same every run.
/// Each is dark or bright enough to read on both the light and dark
/// themes.
pub const PALETTE: [(&str, &str, &str); 10] = [
    ("red", "#d32f2f", "#ffffff"),
    ("blue", "#1565c0", "#ffffff"),
    ("yellow", "#fbc02d", "#1f2328"),
    ("green", "#2e7d32", "#ffffff"),
    ("orange", "#ef6c00", "#ffffff"),
    ("purple", "#6a1b9a", "#ffffff"),
    ("teal", "#00838f", "#ffffff"),
    ("pink", "#c2185b", "#ffffff"),
    ("brown", "#6d4c41", "#ffffff"),
    ("slate", "#546e7a", "#ffffff"),
];

/// Where in the transcript an actor's balloons sit.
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
    /// Where its balloons sit.
    pub side: Side,
    /// Its color: an index into [`PALETTE`].
    pub color: usize,
}

/// What decides an actor's color, other than a palette color named
/// outright: a key it shares, or its own name.
#[derive(PartialEq, Eq)]
enum ColorKey<'a> {
    Shared(String),
    Own(&'a str),
}

/// The palette index of the color called `name`, if there is one.
fn named(name: &str) -> Option<usize> {
    PALETTE
        .iter()
        .position(|(n, _, _)| n.eq_ignore_ascii_case(name))
}

/// Each actor's placement, by name.
pub fn placements(config: &Config) -> BTreeMap<String, Placement> {
    let display = |actor: &free_agent_types::ActorConfig, key: &str| {
        actor
            .settings
            .get("display")
            .and_then(|d| d.get(key))
            .cloned()
    };
    // Colors named outright are kept for the actors that name them.
    let reserved: Vec<usize> = config
        .actors
        .values()
        .filter_map(|a| display(a, "color")?.as_str().and_then(named))
        .collect();
    let mut free = (0..PALETTE.len()).filter(|i| !reserved.contains(i)).cycle();
    let mut keys: Vec<(ColorKey, usize)> = Vec::new();
    let mut unsided = 0;
    let mut placed = BTreeMap::new();
    // In name order, so moving an actor in the file moves no colors.
    let by_name: BTreeMap<_, _> = config.actors.iter().collect();
    for (name, actor) in by_name {
        let color = display(actor, "color");
        let color = match color.as_ref().and_then(Value::as_str).and_then(named) {
            Some(index) => index,
            None => {
                let key = match color {
                    Some(Value::String(key)) => ColorKey::Shared(key),
                    Some(Value::Null) | None => ColorKey::Own(name),
                    Some(other) => ColorKey::Shared(other.to_string()),
                };
                match keys.iter().find(|(seen, _)| *seen == key) {
                    Some((_, index)) => *index,
                    None => {
                        // Every color is named outright: share them.
                        let index = free.next().unwrap_or(keys.len() % PALETTE.len());
                        keys.push((key, index));
                        index
                    }
                }
            }
        };
        let side = match display(actor, "side").as_ref().and_then(Value::as_str) {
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

/// Where the actors of the run that `event` starts are placed, players it
/// dealt roles to among them; `None` for any event but a start.
pub fn started(event: &Event) -> Option<BTreeMap<String, Placement>> {
    let Event::Start { config, deal } = event else {
        return None;
    };
    // A deal that is not of its configuration is a log nobody wrote; its
    // speakers are then drawn in the chat's own way.
    let dealt = config.as_ref().and_then(|c| c.with_deal(deal).ok());
    Some(dealt.as_ref().map(placements).unwrap_or_default())
}

/// What a message's balloon says, or `None` for a thought, which is not
/// an act in the world and is not shown. The balloon already names the
/// speaker, so a broadcast shows its text alone; a message to particular
/// actors starts with whom it is to: `→ adder: [2,3]`. A string payload
/// is its text; any other payload is compact JSON.
pub fn balloon_text(message: &Message) -> Option<String> {
    if message.is_thought() {
        return None;
    }
    let text = match &message.payload {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    Some(match &message.to {
        None => text,
        Some(names) => {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            format!("→ {}: {text}", names.join(", "))
        }
    })
}

/// What an event announces, such as a change in the game or a setting that
/// a model refused: a `log` event whose data has an `announce` string.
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
    fn a_named_color_is_kept_for_its_actor_and_no_actor_is_centered() {
        // Twenty Questions: the host is blue, each player has its own
        // color, and all of them alternate sides. A configuration that asks
        // for the center, as they once could, gets a side like any other.
        let yaml = "
actors:
  host: { kind: llm, display: { color: blue, side: center } }
  alice: { kind: llm }
  bob: { kind: llm }
  carol: { kind: llm }
";
        let blue = named("blue").unwrap();
        assert_eq!(
            placed(yaml),
            [
                row("alice", Side::Left, 0),
                row("bob", Side::Right, 2),
                row("carol", Side::Left, 3),
                row("host", Side::Right, blue),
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
            ],
            "an unknown side counts as none"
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
        let start = Event::Start {
            config: None,
            deal: Vec::new(),
        };
        assert_eq!(announcement(&start), None);
    }

    #[test]
    fn players_are_placed_by_the_roles_they_were_dealt() {
        let event: Event = serde_json::from_value(json!({
            "event": "start",
            "config": {
                "players": { "count": 3, "kind": "llm", "roles": {
                    "wolf": { "count": 1, "display": { "color": "red" } },
                    "villager": { "display": { "color": "green" } },
                } },
                "actors": {},
            },
            "deal": [
                { "name": "Alice", "role": "villager", "block": 0 },
                { "name": "Bob", "role": "wolf", "block": 0 },
                { "name": "Carol", "role": "villager", "block": 0 },
            ],
        }))
        .unwrap();
        let placed: Vec<_> = started(&event)
            .unwrap()
            .into_iter()
            .map(|(name, p)| (name, p.side, p.color))
            .collect();
        let (red, green) = (named("red").unwrap(), named("green").unwrap());
        assert_eq!(
            placed,
            [
                row("Alice", Side::Left, green),
                row("Bob", Side::Right, red),
                row("Carol", Side::Left, green),
            ]
        );
        assert_eq!(started(&Event::Stop { by: None }), None);
    }

    #[test]
    fn a_balloon_shows_the_text_without_the_sender_and_no_thoughts() {
        let message = |from: &str, to: Option<&[&str]>, payload| Message {
            id: format!("{from}/1"),
            from: from.into(),
            to: to.map(|to| to.iter().map(|n| (*n).to_owned()).collect()),
            payload,
        };
        assert_eq!(
            balloon_text(&message("host", None, json!("Question 1: No."))).as_deref(),
            Some("Question 1: No.")
        );
        assert_eq!(
            balloon_text(&message("asker", Some(&["adder"]), json!([2, 3]))).as_deref(),
            Some("→ adder: [2,3]")
        );
        assert_eq!(
            balloon_text(&message("host", Some(&["host"]), json!("start"))),
            None
        );
    }
}
