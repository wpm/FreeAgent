//! The table: a game's open discussions and ballots.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::ballot::{Ballot, Closed, Decision, How, Reveal, Standing, Votes, What, count, most};
use super::{Act, Cast, Change, Choice, Seen, Told, Vote, count_in_words, in_words};
use crate::{Context, Message};

/// A discussion to be opened.
#[derive(Clone, Debug)]
pub struct Discussion {
    /// A short name, such as `wolves`. The table adds a number to make the
    /// discussion's id.
    pub name: String,
    /// Who may speak.
    pub speakers: BTreeSet<String>,
    /// Who hears each line. A speaker does not hear itself.
    pub listeners: BTreeSet<String>,
    /// When it closes by itself, if it does.
    pub limit: Option<Duration>,
}

impl Discussion {
    /// A discussion in which `players` all speak and all listen, with no
    /// time limit.
    pub fn among(name: impl Into<String>, players: BTreeSet<String>) -> Self {
        Discussion {
            name: name.into(),
            speakers: players.clone(),
            listeners: players,
            limit: None,
        }
    }
}

struct OpenBallot {
    rules: Ballot,
    votes: Votes,
    /// What the votes standing decide.
    decision: Option<Decision>,
    /// Counts the decisions, so that a timer set for one that has since
    /// changed is known.
    decisions: u64,
}

/// What a player has yet to be told.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Waiting {
    private: Vec<String>,
    changes: Vec<Change>,
}

/// The key that marks a thought as the table's timer.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Timer {
    /// A discussion or ballot is at its limit.
    TableLimit { id: String },
    /// A ballot's decision, by its number, has stood long enough.
    TableSettled { id: String, decision: u64 },
}

/// What came of a message given to the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A player spoke, and its listeners have been sent what it said.
    Spoke {
        /// The discussion's id.
        discussion: String,
        /// Who spoke.
        speaker: String,
        /// What it said.
        text: String,
    },
    /// A player voted, switched or took its vote back, and the ballot is
    /// still open.
    Voted {
        /// The ballot's id.
        ballot: String,
        /// Who voted.
        voter: String,
    },
    /// A ballot has closed.
    BallotClosed(Closed),
    /// The discussion with this id has reached its limit.
    DiscussionClosed(String),
    /// Nothing: a player did something it may not, or did it too late, and
    /// that has been logged; or a timer fired for something already closed.
    Nothing,
    /// The message is not the table's business.
    Other,
}

/// A game's open discussions and ballots, and what its players have yet to
/// be told. See the [module](super) for how a game uses it.
pub struct Table {
    everyone: BTreeSet<String>,
    /// How many discussions and ballots have been opened.
    opened: u64,
    discussions: BTreeMap<String, Discussion>,
    ballots: BTreeMap<String, OpenBallot>,
    text: Vec<String>,
    waiting: BTreeMap<String, Waiting>,
}

impl Table {
    /// A table for the players named in `everyone`, with nothing open.
    pub fn new(everyone: BTreeSet<String>) -> Self {
        Table {
            everyone,
            opened: 0,
            discussions: BTreeMap::new(),
            ballots: BTreeMap::new(),
            text: Vec::new(),
            waiting: BTreeMap::new(),
        }
    }

    /// Everyone at the table.
    pub fn everyone(&self) -> &BTreeSet<String> {
        &self.everyone
    }

    /// Has everyone at the table told `text`, at the next
    /// [`send`](Self::send).
    pub fn announce(&mut self, text: impl Into<String>) {
        self.text.push(text.into());
    }

    /// Has `player` told `text`, and nobody else, at the next
    /// [`send`](Self::send).
    pub fn whisper(&mut self, player: &str, text: impl Into<String>) {
        self.waiting(player).private.push(text.into());
    }

    /// Takes `player` from the table: from now on it is told no more
    /// announcements. The discussions and ballots open to it stay as they
    /// are.
    pub fn remove(&mut self, player: &str) {
        self.everyone.remove(player);
        self.waiting.remove(player);
    }

    /// Opens a discussion, and gives its id. Its speakers' tools are told at
    /// the next [`send`](Self::send); the words are the game's.
    ///
    /// # Errors
    ///
    /// When it names somebody who is not at the table.
    pub fn discuss(&mut self, discussion: Discussion, ctx: &Context) -> anyhow::Result<String> {
        self.check(discussion.speakers.union(&discussion.listeners))?;
        let id = self.id(&discussion.name);
        ctx.log(json!({ "discussion_opened": {
            "id": id,
            "speakers": discussion.speakers,
            "listeners": discussion.listeners,
            "limit_ms": discussion.limit.map(millis),
        }}));
        if let Some(limit) = discussion.limit {
            ctx.think_after(limit, Timer::TableLimit { id: id.clone() })?;
        }
        for speaker in discussion.speakers.clone() {
            self.changed(
                &speaker,
                Change::MaySpeak {
                    discussion: id.clone(),
                },
            );
        }
        self.discussions.insert(id.clone(), discussion);
        Ok(id)
    }

    /// Changes who may speak in the open discussion `id`. Those who now may,
    /// and those who no longer may, are told at the next
    /// [`send`](Self::send).
    ///
    /// # Errors
    ///
    /// When no such discussion is open, or `speakers` names somebody who is
    /// not at the table.
    pub fn set_speakers(
        &mut self,
        id: &str,
        speakers: BTreeSet<String>,
        ctx: &Context,
    ) -> anyhow::Result<()> {
        self.check(&speakers)?;
        let Some(discussion) = self.discussions.get_mut(id) else {
            bail!("no discussion {id:?} is open");
        };
        let before = std::mem::replace(&mut discussion.speakers, speakers.clone());
        ctx.log(json!({ "discussion_speakers": { "id": id, "speakers": speakers } }));
        for player in speakers.difference(&before) {
            self.changed(
                player,
                Change::MaySpeak {
                    discussion: id.to_owned(),
                },
            );
        }
        for player in before.difference(&speakers) {
            self.changed(player, Change::Closed { id: id.to_owned() });
        }
        Ok(())
    }

    /// Closes the discussion `id`. Its speakers are told at the next
    /// [`send`](Self::send). One that is not open is left as it is.
    pub fn close_discussion(&mut self, id: &str, ctx: &Context) {
        self.end_discussion(id, How::Game, ctx);
    }

    fn end_discussion(&mut self, id: &str, how: How, ctx: &Context) -> bool {
        let Some(discussion) = self.discussions.remove(id) else {
            return false;
        };
        ctx.log(json!({ "discussion_closed": { "id": id, "how": how } }));
        for speaker in &discussion.speakers {
            self.changed(speaker, Change::Closed { id: id.to_owned() });
        }
        true
    }

    /// Opens a ballot, and gives its id. Its voters' tools are told at the
    /// next [`send`](Self::send), with its question; the words are the
    /// game's.
    ///
    /// # Errors
    ///
    /// When it has no voters, a voter has too few options to vote, or it
    /// names somebody who is not at the table.
    pub fn ballot(&mut self, ballot: Ballot, ctx: &Context) -> anyhow::Result<String> {
        if ballot.voters.is_empty() {
            bail!("the ballot {:?} has no voters", ballot.name);
        }
        self.check(ballot.voters.keys())?;
        if let Reveal::AsCast { to, .. } | Reveal::AtClose { to, .. } = &ballot.reveal {
            self.check(to)?;
        }
        for (voter, options) in &ballot.voters {
            if options.choose == 0 || options.from.len() < options.choose {
                bail!(
                    "{voter} cannot choose {} of {} options in the ballot {:?}",
                    options.choose,
                    options.from.len(),
                    ballot.name
                );
            }
        }
        let id = self.id(&ballot.name);
        ctx.log(json!({ "ballot_opened": {
            "id": id,
            "voters": ballot.voters,
            "reveal": ballot.reveal,
            "changes": ballot.changes,
            "settle_ms": millis(ballot.settle),
            "limit_ms": ballot.limit.map(millis),
        }}));
        if let Some(limit) = ballot.limit {
            ctx.think_after(limit, Timer::TableLimit { id: id.clone() })?;
        }
        for (voter, options) in &ballot.voters {
            let change = Change::MayVote {
                ballot: id.clone(),
                question: ballot.question.clone(),
                options: options.from.clone(),
                choose: options.choose,
                changes: ballot.changes,
            };
            self.changed(voter, change);
        }
        self.ballots.insert(
            id.clone(),
            OpenBallot {
                rules: ballot,
                votes: Votes::new(),
                decision: None,
                decisions: 0,
            },
        );
        Ok(id)
    }

    /// Closes the ballot `id` now, with whatever stands. `None` when it is
    /// not open.
    pub fn close_ballot(&mut self, id: &str, ctx: &Context) -> Option<Closed> {
        self.end_ballot(id, How::Game, ctx)
    }

    fn end_ballot(&mut self, id: &str, how: How, ctx: &Context) -> Option<Closed> {
        let ballot = self.ballots.remove(id)?;
        let decision = ballot
            .decision
            .or_else(|| match (&how, &most(&ballot.votes)[..]) {
                (How::Limit, [leader]) => Some(Decision::For(leader.clone())),
                _ => None,
            });
        let closed = Closed {
            id: id.to_owned(),
            votes: ballot.votes,
            decision,
            how,
        };
        ctx.log(json!({ "ballot_closed": {
            "id": closed.id,
            "how": closed.how,
            "votes": closed.votes,
            "decision": closed.decision,
        }}));
        for voter in ballot.rules.voters.keys() {
            self.changed(voter, Change::Closed { id: id.to_owned() });
        }
        if let Reveal::AtClose { to, what } = &ballot.rules.reveal {
            let counts = count(&closed.votes);
            let (words, votes) = match what {
                What::Votes => (each_in_words(&closed.votes), Some(closed.votes.clone())),
                What::Counts => (count_in_words(&counts), None),
            };
            let words = format!("The vote is over. {words}");
            let everyone = self.is_everyone(to);
            if everyone {
                self.announce(words.clone());
            }
            for player in to {
                self.changed(
                    player,
                    Change::Result {
                        ballot: id.to_owned(),
                        votes: votes.clone(),
                        count: counts.clone(),
                    },
                );
                if !everyone {
                    self.whisper(player, words.clone());
                }
            }
        }
        Some(closed)
    }

    /// Whether `id` is a discussion or a ballot that is open.
    pub fn is_open(&self, id: &str) -> bool {
        self.discussions.contains_key(id) || self.ballots.contains_key(id)
    }

    /// Deals with one message to the game: a player's talk or vote, or one
    /// of the table's own timers. Talk goes on to its listeners at once, and
    /// a vote to those who may see it as it is cast.
    ///
    /// # Errors
    ///
    /// When a message cannot be sent; see [`Context::send`].
    pub fn handle(&mut self, message: &Message, ctx: &Context) -> anyhow::Result<Heard> {
        if message.is_thought() {
            return Ok(match Timer::deserialize(&message.payload) {
                Ok(Timer::TableLimit { id }) => match self.end_ballot(&id, How::Limit, ctx) {
                    Some(closed) => Heard::BallotClosed(closed),
                    None if self.end_discussion(&id, How::Limit, ctx) => {
                        Heard::DiscussionClosed(id)
                    }
                    None => Heard::Nothing,
                },
                Ok(Timer::TableSettled { id, decision }) => {
                    let stands = self
                        .ballots
                        .get(&id)
                        .is_some_and(|b| b.decision.is_some() && b.decisions == decision);
                    match stands.then(|| self.end_ballot(&id, How::Decided, ctx)) {
                        Some(Some(closed)) => Heard::BallotClosed(closed),
                        _ => Heard::Nothing,
                    }
                }
                Err(_) => Heard::Other,
            });
        }
        match Act::read(&message.payload) {
            Some(Act::Speak { discussion, text }) => self.speak(message, discussion, text, ctx),
            Some(Act::Vote { ballot, choice }) => self.vote(message, ballot, choice, ctx),
            None => Ok(Heard::Other),
        }
    }

    fn speak(
        &mut self,
        message: &Message,
        id: String,
        text: String,
        ctx: &Context,
    ) -> anyhow::Result<Heard> {
        let speaker = &message.from;
        let Some(discussion) = self.discussions.get(&id) else {
            return Ok(dropped(
                message,
                format!("discussion {id} is not open"),
                ctx,
            ));
        };
        if !discussion.speakers.contains(speaker) {
            return Ok(dropped(
                message,
                format!("{speaker} may not speak in {id}"),
                ctx,
            ));
        }
        let mut to = discussion.listeners.clone();
        to.remove(speaker);
        if !to.is_empty() {
            // What only some of the game hear is private to them.
            let public = self
                .everyone
                .iter()
                .all(|player| player == speaker || to.contains(player));
            let (said, private) = if public {
                (text.clone(), String::new())
            } else {
                (String::new(), text.clone())
            };
            let told = Told {
                speaker: Some(speaker.clone()),
                discussion: (self.discussions.len() > 1).then(|| id.clone()),
                text: said,
                private,
                changes: Vec::new(),
            };
            ctx.send(Some(to), told)?;
        }
        Ok(Heard::Spoke {
            discussion: id,
            speaker: speaker.clone(),
            text,
        })
    }

    fn vote(
        &mut self,
        message: &Message,
        id: String,
        choice: Option<Choice>,
        ctx: &Context,
    ) -> anyhow::Result<Heard> {
        let voter = message.from.clone();
        let Some(ballot) = self.ballots.get_mut(&id) else {
            return Ok(dropped(message, format!("ballot {id} is not open"), ctx));
        };
        let Some(options) = ballot.rules.voters.get(&voter) else {
            return Ok(dropped(
                message,
                format!("{voter} has no vote in {id}"),
                ctx,
            ));
        };
        if let Some(choice) = &choice
            && !options.allow(choice)
        {
            return Ok(dropped(
                message,
                format!("{voter} may not vote so in {id}"),
                ctx,
            ));
        }
        let before = ballot.votes.get(&voter);
        if before.is_some() && !ballot.rules.changes {
            return Ok(dropped(message, format!("{voter} has voted in {id}"), ctx));
        }
        if before == choice.as_ref() {
            // The same vote again changes nothing, so nobody is told.
            return Ok(Heard::Voted { ballot: id, voter });
        }
        match &choice {
            Some(choice) => ballot.votes.insert(voter.clone(), choice.clone()),
            None => ballot.votes.remove(&voter),
        };
        let decision = (ballot.rules.decided)(Standing {
            votes: &ballot.votes,
            voters: ballot.rules.voters.len(),
        });
        let changed = decision != ballot.decision;
        if changed {
            ballot.decisions += 1;
            ballot.decision = decision;
        }
        let settle = ballot.rules.settle;
        let decided = ballot.decision.is_some();
        let number = ballot.decisions;
        self.reveal_vote(
            &id,
            Vote {
                voter: voter.clone(),
                choice,
            },
            ctx,
        )?;
        if changed && decided {
            if settle.is_zero() {
                if let Some(closed) = self.end_ballot(&id, How::Decided, ctx) {
                    return Ok(Heard::BallotClosed(closed));
                }
            } else {
                let timer = Timer::TableSettled {
                    id: id.clone(),
                    decision: number,
                };
                ctx.think_after(settle, timer)?;
            }
        }
        Ok(Heard::Voted { ballot: id, voter })
    }

    /// Logs a vote just cast, and tells those who may see it.
    fn reveal_vote(&self, id: &str, vote: Vote, ctx: &Context) -> anyhow::Result<()> {
        let ballot = &self.ballots[id];
        let count = count(&ballot.votes);
        let seen_by = match &ballot.rules.reveal {
            Reveal::AsCast {
                to,
                what: What::Votes,
            } if self.is_everyone(to) => Seen::Everyone,
            Reveal::AsCast {
                to,
                what: What::Votes,
            } => Seen::Only(to.iter().filter(|p| **p != vote.voter).cloned().collect()),
            Reveal::AsCast {
                what: What::Counts, ..
            }
            | Reveal::AtClose { .. }
            | Reveal::Never => Seen::Only(BTreeSet::new()),
        };
        ctx.log(json!({ "voted": Cast {
            ballot: id.to_owned(),
            vote: vote.clone(),
            count: count.clone(),
            seen_by,
        }}));
        let Reveal::AsCast { to, what } = &ballot.rules.reveal else {
            return Ok(());
        };
        let everyone = self.is_everyone(to);
        let mut to = to.clone();
        to.remove(&vote.voter);
        if to.is_empty() {
            return Ok(());
        }
        let mut words = match (what, &vote.choice) {
            (What::Votes, Some(choice)) => {
                format!("{} votes for {}.", vote.voter, in_words(choice))
            }
            (What::Votes, None) => format!("{} takes their vote back.", vote.voter),
            (What::Counts, _) => "The votes have changed.".to_owned(),
        };
        words.push(' ');
        words.push_str(&count_in_words(&count));
        if ballot.decision.is_some() && !ballot.rules.settle.is_zero() {
            words.push_str(&format!(
                " That decides the vote, which closes in {} unless it changes.",
                humantime::format_duration(ballot.rules.settle)
            ));
        }
        let (text, private) = if everyone {
            (words, String::new())
        } else {
            (String::new(), words)
        };
        let told = Told {
            text,
            private,
            changes: vec![Change::Voted {
                ballot: id.to_owned(),
                vote: (*what == What::Votes).then_some(vote),
                count,
            }],
            ..Told::default()
        };
        ctx.send(Some(to), told)
    }

    /// Sends what the players have yet to be told, one message each. Those
    /// told exactly the same get the same message.
    ///
    /// # Errors
    ///
    /// When a message cannot be sent; see [`Context::send`].
    pub fn send(&mut self, ctx: &Context) -> anyhow::Result<()> {
        let text = std::mem::take(&mut self.text).join("\n");
        let mut waiting = std::mem::take(&mut self.waiting);
        if !text.is_empty() {
            for player in &self.everyone {
                waiting.entry(player.clone()).or_default();
            }
        }
        let mut alike: BTreeMap<Waiting, BTreeSet<String>> = BTreeMap::new();
        for (player, waiting) in waiting {
            alike.entry(waiting).or_default().insert(player);
        }
        for (waiting, players) in alike {
            let mut private = waiting.private.join("\n");
            if text.is_empty() && private.is_empty() {
                // Its tools have something to learn, and the game has no
                // words for it.
                private = changes_in_words(&waiting.changes);
            }
            ctx.send(
                Some(players),
                Told {
                    text: text.clone(),
                    private,
                    changes: waiting.changes,
                    ..Told::default()
                },
            )?;
        }
        Ok(())
    }

    fn id(&mut self, name: &str) -> String {
        self.opened += 1;
        format!("{name}-{}", self.opened)
    }

    /// That everyone in `names` is at the table.
    fn check<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> anyhow::Result<()> {
        match names.into_iter().find(|n| !self.everyone.contains(*n)) {
            Some(stranger) => bail!("{stranger:?} is not at the table"),
            None => Ok(()),
        }
    }

    fn is_everyone(&self, players: &BTreeSet<String>) -> bool {
        *players == self.everyone
    }

    fn changed(&mut self, player: &str, change: Change) {
        // Somebody taken from the table needs no telling.
        if self.everyone.contains(player) {
            self.waiting(player).changes.push(change);
        }
    }

    fn waiting(&mut self, player: &str) -> &mut Waiting {
        self.waiting.entry(player.to_owned()).or_default()
    }
}

/// Logs that `message` was dropped, and why.
fn dropped(message: &Message, why: String, ctx: &Context) -> Heard {
    ctx.log(json!({ "dropped": { "message": message.id, "why": why } }));
    Heard::Nothing
}

/// A duration as the log has it.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn each_in_words(votes: &Votes) -> String {
    if votes.is_empty() {
        return "Nobody voted.".to_owned();
    }
    let votes: Vec<String> = votes
        .iter()
        .map(|(voter, choice)| format!("{voter} voted for {}", in_words(choice)))
        .collect();
    format!("{}.", votes.join("; "))
}

fn changes_in_words(changes: &[Change]) -> String {
    let changes: Vec<String> = changes
        .iter()
        .map(|change| match change {
            Change::MaySpeak { discussion } => format!("You may now speak in {discussion}."),
            Change::Closed { id } => format!("{id} has closed."),
            Change::MayVote { question, .. } => question.clone(),
            // These come with words of their own.
            Change::Voted { .. } | Change::Result { .. } => "The votes have changed.".to_owned(),
        })
        .collect();
    changes.join(" ")
}
