//! A ballot's rules, and how its votes are counted.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::Serialize;

use super::{Choice, Counted};

/// How long a decision must stand before a ballot closes, unless the game
/// says otherwise.
pub const SETTLE: Duration = Duration::from_secs(20);

/// The votes standing, by voter. A voter who has not voted, or has taken
/// its vote back, is not in it.
pub type Votes = BTreeMap<String, Choice>;

/// What one voter may choose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Options {
    /// The options, in the order the voter is shown them.
    pub from: Vec<String>,
    /// How many of them make a vote.
    pub choose: usize,
}

impl Options {
    /// Any one of `from`.
    pub fn one_of(from: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self::some_of(1, from)
    }

    /// Any `choose` of `from`.
    pub fn some_of(choose: usize, from: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Options {
            from: from.into_iter().map(Into::into).collect(),
            choose,
        }
    }

    /// Whether `choice` is a vote these options allow.
    pub fn allow(&self, choice: &Choice) -> bool {
        choice.len() == self.choose && choice.iter().all(|option| self.from.contains(option))
    }
}

/// Who sees a ballot's votes, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reveal {
    /// Nobody.
    Never,
    /// These players, as each vote is cast, with the count so far. The one
    /// who votes is not told of its own vote.
    AsCast {
        /// Who sees.
        to: BTreeSet<String>,
        /// What they see.
        what: What,
    },
    /// These players, once the ballot has closed.
    AtClose {
        /// Who sees.
        to: BTreeSet<String>,
        /// What they see.
        what: What,
    },
}

/// How much of the votes is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// Who voted for what.
    Votes,
    /// How many votes each choice has, and not whose.
    Counts,
}

impl Reveal {
    /// Every vote, with its voter's name, to `to` as it is cast.
    pub fn votes_as_cast(to: BTreeSet<String>) -> Self {
        Reveal::AsCast {
            to,
            what: What::Votes,
        }
    }

    /// Every vote, with its voter's name, to `to` at the close.
    pub fn votes_at_close(to: BTreeSet<String>) -> Self {
        Reveal::AtClose {
            to,
            what: What::Votes,
        }
    }

    /// The number of votes for each choice, to `to` at the close.
    pub fn counts_at_close(to: BTreeSet<String>) -> Self {
        Reveal::AtClose {
            to,
            what: What::Counts,
        }
    }
}

/// The votes at some moment, for a [`Decided`] to judge.
#[derive(Clone, Copy, Debug)]
pub struct Standing<'a> {
    /// The votes standing.
    pub votes: &'a Votes,
    /// How many voters there are, whether or not they have voted.
    pub voters: usize,
}

/// What a ballot decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// This choice.
    For(Choice),
    /// The votes as they stand, for the game to make something of. Any
    /// changed vote is then a changed decision.
    These(Votes),
}

/// Says what the votes standing decide, if anything yet. The module has
/// [`majority`], [`everyone_voted`] and [`all_agree`], and a game may write
/// its own.
pub type Decided = Box<dyn Fn(Standing<'_>) -> Option<Decision>>;

/// How many votes each choice has, most first; choices with as many votes
/// are in alphabetical order.
pub fn count(votes: &Votes) -> Vec<Counted> {
    let mut counts: BTreeMap<&Choice, usize> = BTreeMap::new();
    for choice in votes.values() {
        *counts.entry(choice).or_default() += 1;
    }
    let mut counts: Vec<Counted> = counts
        .into_iter()
        .map(|(choice, votes)| Counted {
            choice: choice.clone(),
            votes,
        })
        .collect();
    counts.sort_by_key(|c| Reverse(c.votes));
    counts
}

/// The choices with the most votes: one if there is a leader, several if
/// they tie, none if nobody has voted.
pub fn most(votes: &Votes) -> Vec<Choice> {
    let counts = count(votes);
    let top = counts.first().map(|c| c.votes);
    counts
        .into_iter()
        .take_while(|c| Some(c.votes) == top)
        .map(|c| c.choice)
        .collect()
}

/// Decided for a choice once more than half of all the voters have it.
pub fn majority(standing: Standing<'_>) -> Option<Decision> {
    count(standing.votes)
        .into_iter()
        .find(|c| c.votes * 2 > standing.voters)
        .map(|c| Decision::For(c.choice))
}

/// Decided once every voter has voted, whatever the votes are.
pub fn everyone_voted(standing: Standing<'_>) -> Option<Decision> {
    (standing.votes.len() == standing.voters).then(|| Decision::These(standing.votes.clone()))
}

/// Decided for a choice once every voter has made it. With one voter, that
/// is once it has voted.
pub fn all_agree(standing: Standing<'_>) -> Option<Decision> {
    match &count(standing.votes)[..] {
        [only] if only.votes == standing.voters => Some(Decision::For(only.choice.clone())),
        _ => None,
    }
}

/// A vote to be held. [`new`](Self::new) makes one with the general rules,
/// and a game changes the fields it wants otherwise.
pub struct Ballot {
    /// A short name, such as `banish`. The table adds a number to make the
    /// ballot's id.
    pub name: String,
    /// What is being decided, in words, for the `vote` tool to show the
    /// voter's model.
    pub question: String,
    /// Who votes, and what each may choose.
    pub voters: BTreeMap<String, Options>,
    /// Who sees the votes, and when.
    pub reveal: Reveal,
    /// What the votes standing decide.
    pub decided: Decided,
    /// How long a decision must stand unchanged before the ballot closes.
    pub settle: Duration,
    /// Whether a voter may switch or take back its vote.
    pub changes: bool,
    /// When the ballot closes whatever stands, if it does.
    pub limit: Option<Duration>,
}

impl Ballot {
    /// A ballot with the general rules: votes may change until the close, a
    /// majority of the voters decides, a decision stands for [`SETTLE`], and
    /// there is no limit.
    pub fn new(
        name: impl Into<String>,
        question: impl Into<String>,
        voters: BTreeMap<String, Options>,
        reveal: Reveal,
    ) -> Self {
        Ballot {
            name: name.into(),
            question: question.into(),
            voters,
            reveal,
            decided: Box::new(majority),
            settle: SETTLE,
            changes: true,
            limit: None,
        }
    }
}

/// Why a ballot closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Its decision stood long enough.
    Decided,
    /// It reached its limit.
    Limit,
    /// The game closed it.
    Game,
}

/// A ballot that has closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    /// Its id.
    pub id: String,
    /// The votes standing at the close. A voter who missed it is absent.
    pub votes: Votes,
    /// What was decided. At the limit that is the choice with the most
    /// votes, if none was decided before, and nothing when choices tie.
    pub decision: Option<Decision>,
    /// Why it closed.
    pub how: How,
}

impl Closed {
    /// The choice decided for, if the ballot decided for one.
    pub fn winner(&self) -> Option<&Choice> {
        match &self.decision {
            Some(Decision::For(choice)) => Some(choice),
            Some(Decision::These(_)) | None => None,
        }
    }
}
