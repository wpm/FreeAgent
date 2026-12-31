//! Twenty Questions: one host and any number of players, who work
//! together to find the object the host has in mind by asking yes-or-no
//! questions. A guess is a question too. If nobody names the object within
//! twenty questions, or before the time limit, the host wins.
//!
//! Everybody is an `llm` actor ([`free_agent::llm`]): the host and the
//! players differ only in their prompts and their tools. Players have
//! `say` and `wait`; the host has [`classify`], whose code is the game's
//! rules. Nothing in code makes the players take turns or cooperate:
//! that is their prompts' job, and the point of the app.
//!
//! It runs from the command line (`twenty-questions game.yaml --log
//! game.jsonl`), or in the Free Agent desktop app, which builds its
//! actors with [`build`] too. `twenty-questions score game.jsonl` scores
//! a finished game from its log ([`score`]).

pub mod classify;
pub mod score;
pub mod words;

use free_agent::{Actor, ActorSpec, BuiltIn, llm};

/// The kinds of actor a Twenty Questions configuration can name.
pub const KINDS: &[&str] = &[llm::KIND];

/// The configurations that come with the app.
pub const DEFAULTS: &[BuiltIn] = &[
    BuiltIn {
        id: "twenty-questions/one-player",
        yaml: include_str!("../one-player.yaml"),
    },
    BuiltIn {
        id: "twenty-questions/three-players",
        yaml: include_str!("../three-players.yaml"),
    },
];

/// `kind` with this app's own tool, `classify`, too.
pub fn add_tools(kind: llm::Kind) -> llm::Kind {
    kind.tool("classify", classify::make)
}

/// The `llm` kind with the `classify` tool.
pub fn kind() -> llm::Kind {
    add_tools(llm::Kind::new())
}

/// Builds an actor of one of [`KINDS`].
///
/// # Errors
///
/// When the kind is not one of [`KINDS`], or the actor's settings are
/// wrong (see [`llm::Kind::build`]).
pub fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
    match spec.kind {
        llm::KIND => kind().build(spec),
        kind => anyhow::bail!("no kind of actor is called {kind:?}"),
    }
}
