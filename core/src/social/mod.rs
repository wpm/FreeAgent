//! Talk and votes: the two things social games are made of.
//!
//! A game's environment, the actor that runs it, holds a [`Table`]. On it
//! the game opens and closes as many [`Discussion`]s and [`Ballot`]s as it
//! likes, whenever it likes. Neither is tied to the game's phases or to the
//! other, and a time limit is optional for both. The table knows nothing of
//! roles, nights or wolves.
//!
//! Players say and vote everything through the environment, which passes
//! on to each player only what that player may know:
//!
//! ```mermaid
//! sequenceDiagram
//!   participant Bob
//!   participant E as environment
//!   participant O as the others
//!   E->>Bob: you may speak, and vote
//!   Bob->>E: speak "I trust Carol."
//!   E->>O: Bob: "I trust Carol."
//!   Bob->>E: vote Dave
//!   E->>O: Bob votes for Dave
//! ```
//!
//! # Discussions
//!
//! Some players may speak, and some hear every line. The game can change
//! who may speak while the discussion is open, as when someone dies.
//!
//! # Ballots
//!
//! Each voter chooses from its own list of options, which may be anything:
//! players, `approve` and `reject`, a team of three. Unless the game says
//! otherwise:
//!
//! - A voter may switch or take back its vote until the close.
//! - The ballot is decided when one choice has the votes of a majority of
//!   the voters ([`majority`]).
//! - It closes once that decision has stood for 20 seconds ([`SETTLE`]). A
//!   changed decision starts the time again.
//! - At its limit, if it has one, the choice with the most votes wins, and
//!   a tie decides nothing.
//!
//! # The game's side
//!
//! The game's actor gives every message it gets to [`Table::handle`], which
//! relays talk, counts votes and says what happened. What the game does in
//! reply collects on the table, and [`Table::send`] sends it: one message
//! for each player, however much changed, so that a new phase wakes its
//! model once.
//!
//! ```
//! use std::collections::BTreeSet;
//!
//! use async_trait::async_trait;
//! use free_agent::social::{Ballot, Discussion, Heard, Options, Reveal, Table};
//! use free_agent::{Actor, Context, Message};
//!
//! /// Everyone talks, votes for a leader, and goes home.
//! struct Election {
//!     table: std::cell::RefCell<Table>,
//! }
//!
//! #[async_trait(?Send)]
//! impl Actor for Election {
//!     async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
//!         let mut table = self.table.borrow_mut();
//!         match table.handle(&message, ctx)? {
//!             Heard::BallotClosed(closed) => {
//!                 println!("{:?}", closed.winner());
//!                 ctx.stop();
//!             }
//!             // The thought this actor starts with.
//!             Heard::Other if message.is_thought() => {
//!                 let all: BTreeSet<String> = table.everyone().clone();
//!                 let options = Options::one_of(all.clone());
//!                 let voters = all.iter().map(|name| (name.clone(), options.clone()));
//!                 let reveal = Reveal::votes_as_cast(all.clone());
//!                 table.announce("Choose a leader.");
//!                 table.discuss(Discussion::among("talk", all.clone()), ctx)?;
//!                 table.ballot(Ballot::new("leader", "Who should lead?", voters.collect(), reveal), ctx)?;
//!                 table.send(ctx)?;
//!             }
//!             _ => {}
//!         }
//!         Ok(())
//!     }
//! }
//! ```
//!
//! # The player's side
//!
//! An `llm` actor's tools [`Speak`] and [`CastVote`] (`speak` and `vote`)
//! are on offer only while the player may use them. Each carries the id of
//! the discussion or ballot that was open when the model's call began, so
//! what a player drafted for one that has closed reaches nobody. A
//! [`Random`] player has no model, and votes at random.

mod ballot;
mod random;
mod table;
mod tools;

pub use ballot::{
    Ballot, Closed, Decided, Decision, How, Options, Reveal, SETTLE, Standing, Votes, What,
    all_agree, count, everyone_voted, majority, most,
};
pub use free_agent_types::social::{
    Act, Cast, Change, Choice, Counted, Seen, Told, Vote, count_in_words, in_words,
};
pub use random::{RANDOM, Random};
pub use table::{Discussion, Heard, Table};
pub use tools::{CastVote, Speak};

#[cfg(test)]
mod tests;
