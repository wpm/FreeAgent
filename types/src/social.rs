//! What a social game's environment and its players send each other.
//!
//! Players talk and vote through the actor that runs the game, never to
//! each other. A player sends an [`Act`]; the environment sends [`Told`].
//! The `free-agent` library's `social` module does both sides' work.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One vote's choice: the options chosen, as many as the ballot asks for.
/// Usually that is one.
pub type Choice = BTreeSet<String>;

/// The options of `choice`, for people to read: `Alice, Bob`.
pub fn in_words(choice: &Choice) -> String {
    let options: Vec<&str> = choice.iter().map(String::as_str).collect();
    options.join(", ")
}

/// What a player does: the payload of its message to the environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    /// Says something in a discussion.
    Speak {
        /// The discussion's id.
        discussion: String,
        /// What the player says.
        text: String,
    },
    /// Votes, or changes its vote.
    Vote {
        /// The ballot's id.
        ballot: String,
        /// What it chooses; `null` takes its vote back.
        choice: Option<Choice>,
    },
}

impl Act {
    /// The act in a message's `payload`, if it is one.
    pub fn read(payload: &Value) -> Option<Self> {
        Self::deserialize(payload).ok()
    }
}

/// What a player is told: the payload of the environment's message to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Told {
    /// The player whose words `text` is, or nobody when it is the
    /// environment that speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// The discussion a player spoke in, when more than one is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion: Option<String>,
    /// Words that everyone in the game is told.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Words for this message's recipients alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private: String,
    /// What has changed in what the player may do, or has been done. The
    /// words above say it too; this is for the player's tools, and for
    /// whoever reads the log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
}

impl Told {
    /// What the message in `payload` tells, if it is an environment's.
    pub fn read(payload: &Value) -> Option<Self> {
        // An empty object would fit too, and says nothing.
        Self::deserialize(payload)
            .ok()
            .filter(|told| *told != Told::default())
    }

    /// All its words: those for everyone, then those for its recipients
    /// alone.
    pub fn words(&self) -> String {
        let parts = [self.text.as_str(), self.private.as_str()];
        let parts: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join("\n")
    }
}

/// Something that changed, in a message's [`Told`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// The player may now speak in a discussion.
    MaySpeak {
        /// The discussion's id.
        discussion: String,
    },
    /// The player may now vote.
    MayVote {
        /// The ballot's id.
        ballot: String,
        /// What is being decided, in words.
        question: String,
        /// What this player may choose from.
        options: Vec<String>,
        /// How many of them it chooses.
        choose: usize,
        /// Whether it may switch or take back its vote.
        changes: bool,
    },
    /// The player may no longer speak in a discussion or vote in a ballot.
    Closed {
        /// The discussion's or ballot's id.
        id: String,
    },
    /// Somebody voted, switched or took a vote back, and this player may
    /// see it.
    Voted {
        /// The ballot's id.
        ballot: String,
        /// Who voted, and for what (`null` when the vote was taken back).
        /// Absent when only the count may be seen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vote: Option<Vote>,
        /// Every choice that has votes, and how many, most first.
        count: Vec<Counted>,
    },
    /// A ballot closed, and this player may see how it went.
    Result {
        /// The ballot's id.
        ballot: String,
        /// Each vote standing at the close, by voter. Absent when only the
        /// count may be seen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        votes: Option<BTreeMap<String, Choice>>,
        /// Every choice that has votes, and how many, most first.
        count: Vec<Counted>,
    },
}

/// One player's vote.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Vote {
    /// Who voted.
    pub voter: String,
    /// For what; `null` when the vote was taken back.
    pub choice: Option<Choice>,
}

/// A vote as the log has it, once it counts: a `log` event of the
/// environment's whose data is `{ "voted": … }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cast {
    /// The ballot's id.
    pub ballot: String,
    /// Who voted, and for what.
    #[serde(flatten)]
    pub vote: Vote,
    /// Every choice that now has votes, and how many, most first.
    pub count: Vec<Counted>,
    /// Who sees this vote as it is cast, besides its voter.
    pub seen_by: Seen,
}

/// Who sees something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    /// Everyone in the game.
    Everyone,
    /// These players alone, or nobody.
    Only(BTreeSet<String>),
}

impl Cast {
    /// The vote in a `log` event's `data`, if it is one.
    pub fn read(data: &Value) -> Option<Self> {
        Self::deserialize(data.get("voted")?).ok()
    }
}

/// `count` for people to read: `Bob 2, Carol 1.`
pub fn count_in_words(count: &[Counted]) -> String {
    if count.is_empty() {
        return "There are no votes now.".to_owned();
    }
    let words: Vec<String> = count
        .iter()
        .map(|c| format!("{} {}", in_words(&c.choice), c.votes))
        .collect();
    // A choice of several options has commas of its own.
    let single = count.iter().all(|c| c.choice.len() == 1);
    format!("{}.", words.join(if single { ", " } else { "; " }))
}

/// How many votes one choice has.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Counted {
    /// The choice.
    pub choice: Choice,
    /// Its votes.
    pub votes: usize,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_relayed_line_is_its_speaker_and_text() {
        let told = Told {
            speaker: Some("Bob".into()),
            text: "I trust Carol.".into(),
            ..Told::default()
        };
        let json = serde_json::to_value(&told).unwrap();
        assert_eq!(json, json!({ "speaker": "Bob", "text": "I trust Carol." }));
        assert_eq!(Told::read(&json), Some(told));
    }

    #[test]
    fn other_payloads_are_not_taken_for_a_games() {
        for payload in [
            json!("hello"),
            json!({}),
            json!([2, 3]),
            json!({ "text": "hi", "to": "adder" }),
            json!({ "numbers": [2, 3] }),
        ] {
            assert_eq!(Told::read(&payload), None, "{payload}");
            assert_eq!(Act::read(&payload), None, "{payload}");
        }
    }

    #[test]
    fn a_vote_is_a_list_and_taking_it_back_is_null() {
        let vote = |choice| Act::Vote {
            ballot: "banish-1".into(),
            choice,
        };
        for (act, json) in [
            (
                vote(Some(Choice::from(["Bob".into()]))),
                json!({ "vote": { "ballot": "banish-1", "choice": ["Bob"] } }),
            ),
            (
                vote(None),
                json!({ "vote": { "ballot": "banish-1", "choice": null } }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&act).unwrap(), json);
            assert_eq!(Act::read(&json), Some(act));
        }
    }
}
