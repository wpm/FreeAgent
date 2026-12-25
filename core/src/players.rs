//! Players given by number, with roles dealt at random.
//!
//! A configuration's `players:` (see
//! [`PlayersConfig`](free_agent_types::PlayersConfig)) says how many players there are and
//! how each role is set up, never who has which. A game says what roles
//! there are, with an enum of its own:
//!
//! ```
//! use free_agent::{Config, Players};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
//! #[serde(rename_all = "snake_case")]
//! enum Role {
//!     Wolf,
//!     Villager,
//! }
//!
//! # fn main() -> anyhow::Result<()> {
//! let config = Config::from_yaml(
//!     "
//! players:
//!   count: 5
//!   kind: llm
//!   roles:
//!     wolf: { count: 1, prompt: [wolf] }
//!     villager: { prompt: [villager] }    # the rest
//! actors: {}
//! prompts: { wolf: Howl., villager: Tremble. }
//! ",
//! )?;
//! let deal = Players::<Role>::new(&config)?.deal(&mut rand::rng());
//! assert_eq!(deal.having(Role::Wolf).count(), 1);
//! assert_eq!(deal.having(Role::Villager).count(), 4);
//! # Ok(())
//! # }
//! ```
//!
//! Everything here is generic over that enum, so a role that does not
//! exist does not compile. In a file, which is only read at run time, it is
//! an error when the players are read, and the error lists the valid ones.
//! [`Episode::from_deal`](crate::Episode::from_deal) makes the actors.

use anyhow::{Context as _, bail};
use rand::Rng;
use rand::seq::SliceRandom;
use serde::de::value::{Error as NameError, StrDeserializer};
use serde::de::{DeserializeOwned, IntoDeserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::names::names;
use crate::{Config, Dealt};

/// A game's roles: a plain enum, whose serde names are what configurations
/// call them. Any type that fits is one.
pub trait Role: Copy + Eq + Serialize + DeserializeOwned {}

impl<R: Copy + Eq + Serialize + DeserializeOwned> Role for R {}

/// The roles of a game that has none. It has no variants, so a
/// configuration that gives its players roles is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoRoles {}

/// One player's place before the deal: a role, if there are any, and which
/// of its blocks.
type Seat<R> = (Option<R>, usize);

/// The players a configuration describes, with each role known to be one of
/// the game's, `R`, and the counts known to add up. [`deal`](Self::deal)
/// says who has which.
#[derive(Clone, Debug)]
pub struct Players<R> {
    names: Vec<String>,
    seats: Vec<Seat<R>>,
}

impl<R: Role> Players<R> {
    /// The players of `config`; none if it has no `players:`. They get
    /// [names](crate::names) in order, skipping any that `actors:` uses.
    ///
    /// # Errors
    ///
    /// When a role is not one of `R`'s, when the blocks' counts do not come
    /// to the number of players, or when an actor cannot be made of one of
    /// the blocks (see [`Config::with_deal`]).
    pub fn new(config: &Config) -> anyhow::Result<Self> {
        Self::read(config).context("players:")
    }

    fn read(config: &Config) -> anyhow::Result<Self> {
        let Some(players) = &config.players else {
            return Ok(Players {
                names: Vec::new(),
                seats: Vec::new(),
            });
        };
        let mut seats: Vec<Seat<R>> = Vec::new();
        let mut rest = None;
        for (name, blocks) in &players.roles {
            let role = role(name)?;
            for (i, block) in blocks.as_slice().iter().enumerate() {
                match block.count {
                    Some(count) => seats.extend(std::iter::repeat_n((Some(role), i), count)),
                    None if rest.is_some() => bail!(
                        "two of the roles' blocks have no count:, and only one can have the players left over"
                    ),
                    None => rest = Some((Some(role), i)),
                }
            }
        }
        if players.roles.is_empty() {
            rest = Some((None, 0));
        }
        if seats.len() > players.count {
            bail!(
                "the roles have {} players between them, but count: is {}",
                seats.len(),
                players.count
            );
        }
        match rest {
            Some(seat) => seats.resize(players.count, seat),
            None if seats.len() < players.count => bail!(
                "{} of the {} players would have no role: raise a role's count:, or leave one out for it to have the rest",
                players.count - seats.len(),
                players.count
            ),
            None => {}
        }
        let players = Players {
            names: names()
                .filter(|name| !config.actors.contains_key(name))
                .take(players.count)
                .collect(),
            seats,
        };
        // Any deal has the same actors under other names, so if this one can
        // be made, all can.
        config.with_deal(&players.seated(players.seats.iter().copied()).logged())?;
        Ok(players)
    }

    fn seated(&self, seats: impl IntoIterator<Item = Seat<R>>) -> Deal<R> {
        Deal {
            players: self
                .names
                .iter()
                .cloned()
                .zip(seats)
                .map(|(name, (role, block))| Dealt { name, role, block })
                .collect(),
        }
    }

    /// Deals the roles and their blocks at random, every way as likely as
    /// any other.
    pub fn deal(&self, rng: &mut impl Rng) -> Deal<R> {
        let mut seats = self.seats.clone();
        seats.shuffle(rng);
        self.seated(seats)
    }

    /// The deal that gives the players `roles`, in the order of their names,
    /// for tests. Players with one role take its blocks in order.
    ///
    /// # Errors
    ///
    /// When `roles` are not those the configuration has, in some order.
    pub fn give(&self, roles: &[R]) -> anyhow::Result<Deal<R>> {
        let mut left = self.seats.clone();
        let mut seats = Vec::new();
        for role in roles {
            match left.iter().position(|(r, _)| *r == Some(*role)) {
                Some(i) => seats.push(left.remove(i)),
                None => bail!("the configuration has fewer players of a role than are given it"),
            }
        }
        if !left.is_empty() {
            bail!("{} players are given no role", left.len());
        }
        Ok(self.seated(seats))
    }
}

/// The role called `name`.
fn role<R: Role>(name: &str) -> anyhow::Result<R> {
    let name: StrDeserializer<NameError> = name.into_deserializer();
    R::deserialize(name).context("roles:")
}

/// Who has which role in one episode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deal<R> {
    players: Vec<Dealt<R>>,
}

impl<R: Role> Deal<R> {
    /// Every player, in the order of their names.
    pub fn players(&self) -> &[Dealt<R>] {
        &self.players
    }

    /// The role of the player called `name`, if there is such a player and
    /// it has one.
    pub fn role(&self, name: &str) -> Option<R> {
        self.players.iter().find(|p| p.name == name)?.role
    }

    /// The names of the players that have `role`.
    pub fn having(&self, role: R) -> impl Iterator<Item = &str> {
        self.players
            .iter()
            .filter(move |p| p.role == Some(role))
            .map(|p| p.name.as_str())
    }

    /// The deal as a log has it, with each role by its name.
    pub fn logged(&self) -> Vec<Dealt> {
        self.players
            .iter()
            .map(|p| Dealt {
                name: p.name.clone(),
                role: p.role.map(role_name),
                block: p.block,
            })
            .collect()
    }
}

/// What a configuration calls `role`.
fn role_name(role: impl Role) -> String {
    match serde_json::to_value(role) {
        Ok(Value::String(name)) => name,
        // A plain enum is written as its name, so this is another type.
        Ok(other) => other.to_string(),
        Err(e) => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Card {
        Wolf,
        Seer,
        Villager,
    }
    use Card::{Seer, Villager, Wolf};

    fn players<R: Role>(players: &str) -> anyhow::Result<Players<R>> {
        let yaml = format!("players: {players}\nactors: {{ Bob: {{ kind: game }} }}");
        Players::new(&Config::from_yaml(&yaml).unwrap())
    }

    const FIVE: &str = "{ count: 5, kind: k, roles: {
        wolf: [{ count: 1 }, { count: 1, tone: quiet }], seer: { count: 1 }, villager: } }";

    #[test]
    fn every_player_gets_each_role_and_each_block_over_many_deals() {
        let players = players::<Card>(FIVE).unwrap();
        let mut rng = StdRng::seed_from_u64(1);
        let mut seen = BTreeSet::new();
        for _ in 0..500 {
            let deal = players.deal(&mut rng);
            assert_eq!(deal.having(Wolf).count(), 2);
            assert_eq!(deal.having(Seer).count(), 1);
            assert_eq!(deal.having(Villager).count(), 2);
            for p in deal.players() {
                seen.insert((p.name.clone(), p.role, p.block));
            }
        }
        // Bob is an actor's name already.
        for name in ["Alice", "Carol", "Dave", "Eve", "Frank"] {
            for (role, block) in [(Wolf, 0), (Wolf, 1), (Seer, 0), (Villager, 0)] {
                assert!(seen.contains(&(name.into(), Some(role), block)), "{name}");
            }
        }
        assert_eq!(seen.len(), 5 * 4);
    }

    #[test]
    fn a_test_can_give_the_deal() {
        let players = players::<Card>(FIVE).unwrap();
        let deal = players
            .give(&[Seer, Wolf, Villager, Wolf, Villager])
            .unwrap();
        assert_eq!(deal.role("Alice"), Some(Seer));
        assert_eq!(deal.role("Bob"), None);
        assert_eq!(deal.having(Wolf).collect::<Vec<_>>(), ["Carol", "Eve"]);
        let blocks: Vec<usize> = deal.players().iter().map(|p| p.block).collect();
        assert_eq!(blocks, [0, 0, 0, 1, 0]);
        assert_eq!(deal.logged()[1].role.as_deref(), Some("wolf"));
        assert!(players.give(&[Seer]).is_err());
        assert!(players.give(&[Seer; 5]).is_err());
    }

    #[test]
    fn players_without_roles_are_alike() {
        let deal = players::<NoRoles>("{ count: 2, kind: k }")
            .unwrap()
            .deal(&mut rand::rng());
        let names: Vec<&str> = deal.players().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Alice", "Carol"]);
        assert!(deal.players().iter().all(|p| p.role.is_none()));
    }

    #[test]
    fn players_that_do_not_add_up_are_errors_that_say_so() {
        for (yaml, expected) in [
            (
                "{ count: 2, kind: k, roles: { wolf: { count: 3 } } }",
                "3 players between them, but count: is 2",
            ),
            (
                "{ count: 5, kind: k, roles: { wolf: { count: 3 } } }",
                "2 of the 5 players would have no role",
            ),
            (
                "{ count: 5, kind: k, roles: { wolf: , villager: } }",
                "only one can have the players left over",
            ),
            (
                "{ count: 5, kind: k, roles: { wolf: [{}, {}] } }",
                "only one can have the players left over",
            ),
            (
                "{ count: 5, kind: k, roles: { witch: } }",
                "unknown variant `witch`, expected one of `wolf`, `seer`, `villager`",
            ),
            ("{ count: 5, roles: { wolf: } }", "no kind"),
        ] {
            let error = format!("{:#}", players::<Card>(yaml).unwrap_err());
            assert!(error.contains(expected), "{yaml}: {error}");
        }
        let error = players::<NoRoles>("{ count: 5, kind: k, roles: { wolf: } }").unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("`wolf`"), "{error}");
        assert!(error.contains("no variants"), "{error}");
    }
}
