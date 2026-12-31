//! Werewolf: a few werewolves hide among villagers. By night the werewolves
//! choose somebody to kill, and by day the village votes on whom to banish.
//! The villagers win once the last werewolf is dead, and the werewolves once
//! they are at least as many as everyone else.
//!
//! The game is run by its environment, the [`WEREWOLF`] kind of actor, which
//! is code and has no model ([`game`]). All talk and every vote goes through
//! it, and it passes on to each player only what that player may know. The
//! players are `llm` actors, or `random` ones that need no model
//! ([`free_agent::social`]).
//!
//! A configuration gives the number of players and how each [`Role`] is set
//! up. Who has which role is dealt at random for every episode
//! ([`free_agent::players`]).
//!
//! The rules in code say what players can do. What they had better do, such
//! as talking before they vote, is for their prompts to say.
//!
//! It runs from the command line (`werewolf game.yaml --log game.jsonl`), or
//! in the Free Agent desktop app.

pub mod game;
mod role;
mod words;

use std::io::Write;

use free_agent::social::{RANDOM, Random};
use free_agent::{Actor, ActorSpec, BuiltIn, Config, Deal, Episode, llm};

pub use role::{Role, Side};

/// The kind of actor that runs the game.
pub const WEREWOLF: &str = "werewolf";

/// The kinds of actor a Werewolf configuration can name.
pub const KINDS: &[&str] = &[WEREWOLF, RANDOM, llm::KIND];

/// The configurations that come with the app.
pub const DEFAULTS: &[BuiltIn] = &[
    BuiltIn {
        id: "werewolf/seven-players",
        yaml: include_str!("../seven-players.yaml"),
    },
    BuiltIn {
        id: "werewolf/two-models",
        yaml: include_str!("../two-models.yaml"),
    },
    BuiltIn {
        id: "werewolf/random",
        yaml: include_str!("../random.yaml"),
    },
];

/// Builds an actor of one of [`KINDS`], in a game whose players were dealt
/// `deal`.
///
/// # Errors
///
/// When the kind is not one of [`KINDS`], the actor's settings are wrong, or
/// the game cannot be played (see [`game::Werewolf::build`]).
pub fn build(spec: &ActorSpec, deal: &Deal<Role>) -> anyhow::Result<Box<dyn Actor>> {
    match spec.kind {
        WEREWOLF => game::Werewolf::build(spec, deal),
        RANDOM => Random::build(spec),
        llm::KIND => llm::Kind::new().build(spec),
        kind => anyhow::bail!("no kind of actor is called {kind:?}"),
    }
}

/// An episode of the game `config` describes, with its roles dealt at
/// random, that writes its log to `log`.
///
/// # Errors
///
/// When the configuration's `players:` are wrong, such as a role that is
/// not a [`Role`], or an actor cannot be built (see [`build`]).
pub fn episode(config: &Config, log: impl Write + 'static) -> anyhow::Result<Episode> {
    Episode::dealt(config, build, log)
}
