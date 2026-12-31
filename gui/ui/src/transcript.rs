//! What the transcript says of a run, from its events. A live run and one
//! loaded from its log become entries here alike, so they look the same.

use std::collections::{BTreeMap, BTreeSet};

use free_agent_types::social::{Act, Cast, Change, Seen, Told, count_in_words, in_words};
use free_agent_types::{Dealt, Event, Message};

use crate::layout::{announcement, balloon_text};

/// The name of the entries that are the app's, not an actor's.
pub const NOTICE: &str = "notice";

/// The name of the entries that announce something, such as a change in
/// the game, or what a game's environment says.
pub const ANNOUNCE: &str = "announce";

/// What a label calls the game itself, which is no actor's name.
const GAME: &str = "Game";

/// One entry of the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The actor that speaks, or [`NOTICE`] or [`ANNOUNCE`].
    pub name: String,
    /// What is written over the balloon: who speaks, and to whom unless it
    /// is to everyone. Nothing, over a notice or what everyone is told.
    pub label: Option<String>,
    /// What it says, in Markdown.
    pub text: String,
}

impl Entry {
    fn notice(text: String) -> Self {
        Self {
            name: NOTICE.into(),
            label: None,
            text,
        }
    }

    fn announce(text: String) -> Self {
        Self {
            name: ANNOUNCE.into(),
            label: None,
            text,
        }
    }
}

/// The environment's words as Markdown that keeps their lines.
fn lines(text: &str) -> String {
    text.replace('\n', "\n\n")
}

/// What the balloon of a player who voted says: the vote, and how the
/// ballot stands with it.
fn vote_text(cast: &Cast) -> String {
    let unseen = matches!(&cast.seen_by, Seen::Only(names) if names.is_empty());
    let mut text = match &cast.vote.choice {
        Some(choice) if unseen => format!("Chooses **{}**.", in_words(choice)),
        Some(choice) => format!("Votes for **{}**.", in_words(choice)),
        None => "Takes the vote back.".to_owned(),
    };
    // The count of a lone vote says nothing new.
    if cast.vote.choice.is_none() || cast.count.iter().map(|c| c.votes).sum::<usize>() > 1 {
        text = format!("{text} *{}*", count_in_words(&cast.count));
    }
    text
}

/// Turns one run's events into entries, in order.
///
/// Players of a social game talk and vote through its environment. What
/// each sends there is not shown; what the environment passes on is, as the
/// player's own words, so what is on screen is what was heard. A vote is
/// shown once it counts.
#[derive(Clone, Default)]
pub struct Teller {
    /// The role each player was dealt, by the player's name.
    roles: BTreeMap<String, String>,
    /// What the environment has just told everyone. It sends each of them a
    /// message with the same words, one after another.
    told: Option<String>,
    /// Whether an event has said how the run ended.
    ended: bool,
    /// Whether an event has said that it failed.
    failed: bool,
}

impl Teller {
    /// The entries for the run's next event: none, if it does not show.
    pub fn event(&mut self, event: &Event) -> Vec<Entry> {
        if let Event::Send {
            message,
            recipients,
        } = event
        {
            return self.send(message, recipients);
        }
        self.told = None;
        self.other(event).into_iter().collect()
    }

    /// An actor's name, with its role if it was dealt one: `Carol (seer)`.
    fn named(&self, name: &str) -> String {
        match self.roles.get(name) {
            Some(role) => format!("{name} ({role})"),
            None => name.to_owned(),
        }
    }

    /// The label of what `from` says to the actors in `to`:
    /// `Alice (werewolf) to Bob (werewolf)`.
    fn to(&self, from: &str, to: &BTreeSet<String>) -> String {
        let to: Vec<String> = to.iter().map(|name| self.named(name)).collect();
        format!("{from} to {}", to.join(", "))
    }

    /// The label of what the actor `name` does where only the actors in
    /// `seen` can see it: everyone for `None`, only the game if empty.
    fn label(&self, name: &str, seen: Option<&BTreeSet<String>>) -> String {
        let name = self.named(name);
        match seen {
            None => name,
            Some(seen) if seen.is_empty() => format!("{name} to {GAME}"),
            Some(seen) => self.to(&name, seen),
        }
    }

    fn send(&mut self, message: &Message, recipients: &BTreeSet<String>) -> Vec<Entry> {
        if message.is_thought() || Act::read(&message.payload).is_some() {
            return Vec::new();
        }
        let Some(told) = Told::read(&message.payload) else {
            let entry = balloon_text(message).map(|text| Entry {
                label: Some(self.label(&message.from, message.to.as_ref())),
                name: message.from.clone(),
                text,
            });
            return entry.into_iter().collect();
        };
        if let Some(name) = told.speaker {
            let (seen, text) = if told.private.is_empty() {
                (None, told.text)
            } else {
                (Some(recipients), told.private)
            };
            return vec![Entry {
                label: Some(self.label(&name, seen)),
                name,
                text,
            }];
        }
        if told
            .changes
            .iter()
            .any(|c| matches!(c, Change::Voted { .. }))
        {
            // The voter's own balloon has it.
            return Vec::new();
        }
        let mut entries = Vec::new();
        if !told.text.is_empty() && self.told.as_ref() != Some(&told.text) {
            entries.push(Entry::announce(lines(&told.text)));
            self.told = Some(told.text);
        }
        if !told.private.is_empty() {
            entries.push(Entry {
                label: Some(self.to(GAME, recipients)),
                ..Entry::announce(lines(&told.private))
            });
        }
        entries
    }

    fn other(&mut self, event: &Event) -> Option<Entry> {
        match event {
            Event::Log { data, .. } => match Cast::read(data) {
                Some(cast) => {
                    let seen = match &cast.seen_by {
                        Seen::Everyone => None,
                        Seen::Only(names) => Some(names),
                    };
                    Some(Entry {
                        label: Some(self.label(&cast.vote.voter, seen)),
                        text: vote_text(&cast),
                        name: cast.vote.voter,
                    })
                }
                None => announcement(event).map(|text| Entry::announce(text.into())),
            },
            Event::Error { actor, id, error } => {
                self.ended = true;
                self.failed = true;
                Some(Entry::notice(format!(
                    "**{actor} failed handling {id}:** {error}"
                )))
            }
            Event::Stop { by } => {
                self.ended = true;
                Some(Entry::notice(match by {
                    Some(actor) => format!("*{actor} stopped the episode.*"),
                    None => "*The episode was stopped.*".into(),
                }))
            }
            Event::Start { deal, .. } => {
                let role = |dealt: &Dealt| Some((dealt.name.clone(), dealt.role.clone()?));
                self.roles = deal.iter().filter_map(role).collect();
                None
            }
            Event::Send { .. } | Event::Deliver { .. } | Event::Timer { .. } => None,
        }
    }

    /// Whether the run has said that it failed, and why.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The entries after the last event: that the run never finished, if
    /// no event said how it ended, and where its log is.
    pub fn finish(&self, log: &str) -> Vec<Entry> {
        let unfinished =
            (!self.ended).then(|| Entry::notice("*The episode did not finish.*".into()));
        unfinished
            .into_iter()
            .chain([Entry::notice(format!("*Log: `{log}`*"))])
            .collect()
    }
}

/// Every entry of a run that is over, whose log is at `log`.
pub fn entries(events: &[Event], log: &str) -> Vec<Entry> {
    let mut teller = Teller::default();
    let mut all: Vec<Entry> = events.iter().flat_map(|e| teller.event(e)).collect();
    all.extend(teller.finish(log));
    all
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn events(json: serde_json::Value) -> Vec<Event> {
        serde_json::from_value(json).unwrap()
    }

    /// Each entry's name, label if it has one, and text.
    fn texts(events: &[Event]) -> Vec<(String, String, String)> {
        entries(events, "run.jsonl")
            .into_iter()
            .map(|e| (e.name, e.label.unwrap_or_default(), e.text))
            .collect()
    }

    /// An entry without a label.
    fn row(name: &str, text: &str) -> (String, String, String) {
        labelled(name, "", text)
    }

    fn labelled(name: &str, label: &str, text: &str) -> (String, String, String) {
        (name.into(), label.into(), text.into())
    }

    #[test]
    fn a_finished_run_shows_what_was_said_announced_and_how_it_ended() {
        let run = events(json!([
            { "event": "start" },
            { "event": "send", "recipients": ["host"],
              "message": { "id": "host/1", "from": "host", "to": ["host"], "payload": "go" } },
            { "event": "log", "actor": "host", "data": { "announce": "The game begins" } },
            { "event": "log", "actor": "host", "data": { "note": 1 } },
            { "event": "send", "recipients": ["a"],
              "message": { "id": "host/2", "from": "host", "to": null, "payload": "Hello." } },
            { "event": "send", "recipients": ["a"],
              "message": { "id": "host/3", "from": "host", "to": ["a"], "payload": [2, 3] } },
            { "event": "deliver", "actor": "a", "id": "host/2" },
            { "event": "stop", "by": "host" }
        ]));
        assert_eq!(
            texts(&run),
            [
                row(ANNOUNCE, "The game begins"),
                labelled("host", "host", "Hello."),
                labelled("host", "host to a", "[2,3]"),
                row(NOTICE, "*host stopped the episode.*"),
                row(NOTICE, "*Log: `run.jsonl`*"),
            ]
        );
    }

    #[test]
    fn a_social_game_shows_what_was_heard_once_and_says_who_heard_it() {
        let send = |from: &str, to: &[&str], payload: serde_json::Value| {
            json!({ "event": "send", "recipients": to,
                "message": { "id": "m/1", "from": from, "to": to, "payload": payload } })
        };
        let voted = |voter: &str, choice, seen_by| {
            json!({ "event": "log", "actor": "env", "data": { "voted": {
                "ballot": "b-1", "voter": voter, "choice": choice, "seen_by": seen_by,
                "count": [{ "choice": ["Bob"], "votes": 2 }, { "choice": ["Eve"], "votes": 1 }],
            } } })
        };
        let run = events(json!([
            { "event": "start", "deal": [
                { "name": "Alice", "role": "werewolf" },
                { "name": "Carol", "role": "werewolf" },
                { "name": "Eve", "role": "seer" },
                { "name": "Bob" },
            ] },
            // The same words for everyone are one entry.
            send("env", &["Alice"], json!({ "text": "Night.\nHush.", "private": "You are a wolf." })),
            send("env", &["Bob", "Eve"], json!({ "text": "Night.\nHush." })),
            // What a player sends the environment is not shown, but what is
            // passed on is.
            send("Alice", &["env"], json!({ "speak": { "discussion": "d-1", "text": "Bob?" } })),
            send("env", &["Carol"], json!({ "speaker": "Alice", "private": "Bob?" })),
            send("env", &["Bob", "Carol"], json!({ "speaker": "Alice", "text": "Morning!" })),
            // A vote that did not count is not shown.
            send("Bob", &["env"], json!({ "vote": { "ballot": "b-0", "choice": ["Eve"] } })),
            voted("Bob", json!(["Eve"]), json!("everyone")),
            send("env", &["Alice", "Eve"], json!({ "text": "Bob votes for Eve.", "changes": [
                { "voted": { "ballot": "b-1", "vote": { "voter": "Bob", "choice": ["Eve"] }, "count": [] } },
            ] })),
            voted("Alice", json!(["Bob"]), json!({ "only": ["Carol"] })),
            voted("Eve", json!(["Bob"]), json!({ "only": [] })),
            voted("Bob", json!(null), json!("everyone")),
            // The same words said again later are shown again.
            send("env", &["Bob"], json!({ "text": "Night.\nHush." })),
        ]));
        let shown = texts(&run);
        assert_eq!(
            shown[..shown.len() - 2],
            [
                row(ANNOUNCE, "Night.\n\nHush."),
                labelled(ANNOUNCE, "Game to Alice (werewolf)", "You are a wolf."),
                labelled("Alice", "Alice (werewolf) to Carol (werewolf)", "Bob?"),
                labelled("Alice", "Alice (werewolf)", "Morning!"),
                labelled("Bob", "Bob", "Votes for **Eve**. *Bob 2, Eve 1.*"),
                labelled(
                    "Alice",
                    "Alice (werewolf) to Carol (werewolf)",
                    "Votes for **Bob**. *Bob 2, Eve 1.*"
                ),
                labelled(
                    "Eve",
                    "Eve (seer) to Game",
                    "Chooses **Bob**. *Bob 2, Eve 1.*"
                ),
                labelled("Bob", "Bob", "Takes the vote back. *Bob 2, Eve 1.*"),
                row(ANNOUNCE, "Night.\n\nHush."),
            ]
        );
    }

    #[test]
    fn a_failed_run_says_why() {
        let run = events(json!([
            { "event": "start" },
            { "event": "error", "actor": "a", "id": "a/1", "error": "no key" },
            { "event": "stop" }
        ]));
        assert_eq!(
            texts(&run)[..2],
            [
                row(NOTICE, "**a failed handling a/1:** no key"),
                row(NOTICE, "*The episode was stopped.*"),
            ]
        );
    }

    #[test]
    fn a_run_cut_short_says_so() {
        assert_eq!(
            texts(&events(json!([{ "event": "start" }]))),
            [
                row(NOTICE, "*The episode did not finish.*"),
                row(NOTICE, "*Log: `run.jsonl`*"),
            ]
        );
    }
}
