//! What the transcript says of a run, from its events. A live run and one
//! loaded from its log become entries here alike, so they look the same.

use free_agent_types::Event;

use crate::layout::{announcement, balloon_text};

/// The name of the entries that are the app's, not an actor's.
pub const NOTICE: &str = "notice";

/// The name of the entries that announce something, such as a change in
/// the game.
pub const ANNOUNCE: &str = "announce";

/// One entry of the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The actor that speaks, or [`NOTICE`] or [`ANNOUNCE`].
    pub name: String,
    /// What it says, in Markdown.
    pub text: String,
}

impl Entry {
    fn notice(text: String) -> Self {
        Self {
            name: NOTICE.into(),
            text,
        }
    }
}

/// Turns one run's events into entries, in order.
#[derive(Clone, Default)]
pub struct Teller {
    /// Whether an event has said how the run ended.
    ended: bool,
    /// Whether an event has said that it failed.
    failed: bool,
}

impl Teller {
    /// The entry for the run's next event, if it shows.
    pub fn event(&mut self, event: &Event) -> Option<Entry> {
        match event {
            Event::Send { message, .. } => balloon_text(message).map(|text| Entry {
                name: message.from.clone(),
                text,
            }),
            Event::Log { .. } => announcement(event).map(|text| Entry {
                name: ANNOUNCE.into(),
                text: text.into(),
            }),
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
            Event::Start { .. } | Event::Deliver { .. } | Event::Timer { .. } => None,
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
    let mut all: Vec<Entry> = events.iter().filter_map(|e| teller.event(e)).collect();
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

    fn texts(events: &[Event]) -> Vec<(String, String)> {
        entries(events, "run.jsonl")
            .into_iter()
            .map(|e| (e.name, e.text))
            .collect()
    }

    fn row(name: &str, text: &str) -> (String, String) {
        (name.into(), text.into())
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
            { "event": "deliver", "actor": "a", "id": "host/2" },
            { "event": "stop", "by": "host" }
        ]));
        assert_eq!(
            texts(&run),
            [
                row(ANNOUNCE, "The game begins"),
                row("host", "Hello."),
                row(NOTICE, "*host stopped the episode.*"),
                row(NOTICE, "*Log: `run.jsonl`*"),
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
