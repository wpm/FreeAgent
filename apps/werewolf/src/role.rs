//! The roles, and the sides they play for.
//!
//! Every `match` on a [`Role`] names each one, with no catch-all, so that a
//! new role does not compile until every rule says what it does.

use serde::{Deserialize, Serialize};

/// What a player is. A configuration calls it by its name in lower case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Chooses, with the other werewolves, whom to kill each night.
    Werewolf,
    /// Protects one player each night.
    Doctor,
    /// Learns one player's side each night.
    Seer,
    /// Has only its voice and its vote.
    Villager,
}

impl Role {
    /// Every role.
    pub const ALL: [Role; 4] = [Role::Werewolf, Role::Doctor, Role::Seer, Role::Villager];

    /// The side it plays for.
    pub fn side(self) -> Side {
        match self {
            Role::Werewolf => Side::Werewolves,
            Role::Doctor | Role::Seer | Role::Villager => Side::Villagers,
        }
    }

    /// What it is called, for `count` players.
    pub(crate) fn title(self, count: usize) -> &'static str {
        match (self, count) {
            (Role::Werewolf, 1) => "werewolf",
            (Role::Werewolf, _) => "werewolves",
            (Role::Doctor, 1) => "doctor",
            (Role::Doctor, _) => "doctors",
            (Role::Seer, 1) => "seer",
            (Role::Seer, _) => "seers",
            (Role::Villager, 1) => "villager",
            (Role::Villager, _) => "villagers",
        }
    }
}

/// Who wins and loses together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// The werewolves, who win once they are at least as many as everyone
    /// else.
    Werewolves,
    /// Everyone else, who win once the last werewolf is dead.
    Villagers,
}
