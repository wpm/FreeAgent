//! The game's rules: the environment, and the phases it goes through.
//!
//! Each phase is a type of its own, and moving on from one consumes it and
//! gives the next, so a move the game does not have does not compile:
//!
//! ```mermaid
//! stateDiagram-v2
//!   [*] --> Night: tell each player its role
//!   Night --> Day: resolve the hunt
//!   Night --> Over: a side has won
//!   Day --> Night: resolve the vote
//!   Day --> Over: a side has won
//!   Over --> [*]: log the outcome, stop
//! ```
//!
//! | Ballot | Voters | Who sees it | Decided when | What it does |
//! |---|---|---|---|---|
//! | `banish` (day) | everyone alive | everyone alive, as cast | a majority has stood | that player goes; at the limit the most votes, and a tie sends nobody |
//! | `hunt` (night) | the werewolves | the werewolves, as cast | a majority has stood | that player is killed; at the limit the most votes, with a tie broken at random |
//! | `protect` (night) | one doctor | nobody | the doctor has voted | that player is not killed |
//! | `check` (night) | one seer | nobody | the seer has voted | the seer learns that player's side |
//!
//! Anyone alive but the voter may be chosen. With several doctors or
//! seers, each has a ballot of its own.
//!
//! # Settings
//!
//! ```yaml
//! actors:
//!   environment:
//!     kind: werewolf
//!     thoughts: [start]   # needed: it begins the game
//!     night: 2m           # optional: the most a night may take
//!     day: 8m             # optional: the most a day may take
//!     settle: 20s         # how long a decision must stand
//!     seed: 1             # optional: breaks ties the same way each time
//! ```
//!
//! # The log
//!
//! Beside the deal, and what [`Table`] logs of discussions and ballots, the
//! environment logs these facts: `seed`, `phase`, `finding` (what a seer
//! learned), `tie` (what was chosen at random, and from what), `death`, and
//! at the end `outcome`, with the side that won and who was alive. It says
//! nothing of how well anyone played.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use anyhow::{Context as _, bail};
use async_trait::async_trait;
use free_agent::social::{
    Ballot, Choice, Closed, Discussion, Heard, Options, Reveal, SETTLE, Table, all_agree, most,
};
use free_agent::{Actor, ActorSpec, Context, Deal, Message};
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Role, Side, words};

/// The environment's settings.
#[derive(Clone, Debug, Deserialize)]
struct Settings {
    /// The most a night may take.
    #[serde(default, with = "humantime_serde")]
    night: Option<Duration>,
    /// The most a day may take.
    #[serde(default, with = "humantime_serde")]
    day: Option<Duration>,
    /// How long a decision must stand.
    #[serde(default = "settle", with = "humantime_serde")]
    settle: Duration,
    /// Where the random numbers that break ties start.
    #[serde(default)]
    seed: Option<u64>,
}

fn settle() -> Duration {
    SETTLE
}

/// The environment: the actor that runs the game.
pub struct Werewolf {
    settings: Settings,
    game: RefCell<Game>,
}

/// Everything that changes.
struct Game {
    state: State,
    /// The phase now; none before the game has begun.
    phase: Option<Phase>,
}

/// What the game knows, whatever the phase.
struct State {
    table: Table,
    /// Every player's role, the dead included.
    roles: BTreeMap<String, Role>,
    alive: BTreeSet<String>,
    /// Which night, and the day after it, this is.
    round: u32,
    /// What each seer has learned.
    findings: BTreeMap<String, BTreeMap<String, Side>>,
    seed: u64,
    rng: StdRng,
}

/// The phase the game is in.
enum Phase {
    Night(Night),
    Day(Day),
    Over(Over),
}

/// A night: the werewolves talk, and those with something to choose choose
/// it.
struct Night {
    /// The werewolves' discussion, when there are at least two.
    talk: Option<String>,
    /// The ballots still open, by id.
    open: BTreeMap<String, NightBallot>,
    /// Whom the werewolves have chosen.
    victim: Option<String>,
    /// Whom the doctors have.
    safe: BTreeSet<String>,
}

/// What one of a night's ballots is for.
enum NightBallot {
    Hunt,
    /// The doctor's, by name.
    Protect(String),
    /// The seer's, by name.
    Check(String),
}

/// A day: everyone talks, and votes on whom to banish.
struct Day {
    talk: String,
    ballot: String,
}

/// The end: a side has won.
struct Over {
    winner: Side,
}

/// What a night can lead to.
enum AfterNight {
    Day(Day),
    Over(Over),
}

/// What a day can lead to.
enum AfterDay {
    Night(Night),
    Over(Over),
}

impl From<AfterNight> for Phase {
    fn from(next: AfterNight) -> Self {
        match next {
            AfterNight::Day(day) => Phase::Day(day),
            AfterNight::Over(over) => Phase::Over(over),
        }
    }
}

impl From<AfterDay> for Phase {
    fn from(next: AfterDay) -> Self {
        match next {
            AfterDay::Night(night) => Phase::Night(night),
            AfterDay::Over(over) => Phase::Over(over),
        }
    }
}

impl State {
    /// The living who have `role`.
    fn living(&self, role: Role) -> BTreeSet<String> {
        self.alive
            .iter()
            .filter(|name| self.roles[*name] == role)
            .cloned()
            .collect()
    }

    /// The side that has won, if one has.
    fn winner(&self) -> Option<Side> {
        let wolves = self
            .alive
            .iter()
            .filter(|name| self.roles[*name].side() == Side::Werewolves)
            .count();
        if wolves == 0 {
            Some(Side::Villagers)
        } else if wolves * 2 >= self.alive.len() {
            Some(Side::Werewolves)
        } else {
            None
        }
    }

    /// Everyone alive but `voter`: whom it may choose.
    fn others(&self, voter: &str) -> Options {
        Options::one_of(self.alive.iter().filter(|name| *name != voter).cloned())
    }

    /// One of the voters `who`, each choosing among everyone else alive.
    fn voters(&self, who: &BTreeSet<String>) -> BTreeMap<String, Options> {
        who.iter()
            .map(|voter| (voter.clone(), self.others(voter)))
            .collect()
    }

    /// Kills `player`, who is told so. It leaves the table once what there
    /// is to say has been sent.
    fn kill(&mut self, player: &str, how: &str, ctx: &Context) {
        self.alive.remove(player);
        ctx.log(json!({ "death": { "player": player, "how": how } }));
        self.table.whisper(player, words::DEAD);
    }

    /// Sends what there is to say, the last there is for anyone who has
    /// just died.
    fn send(&mut self, ctx: &Context) -> anyhow::Result<()> {
        self.table.send(ctx)?;
        for name in self.table.everyone().clone() {
            if !self.alive.contains(&name) {
                self.table.remove(&name);
            }
        }
        Ok(())
    }
}

/// The one player `choice` names.
fn chosen(choice: &Choice) -> Option<&str> {
    choice.first().map(String::as_str)
}

impl Night {
    /// The first night, or the night after a day.
    fn fall(state: &mut State, settings: &Settings, ctx: &Context) -> anyhow::Result<Self> {
        state.round += 1;
        ctx.log(json!({ "phase": { "night": state.round } }));
        state
            .table
            .announce(words::night(state.round, settings.night));
        let pack = state.living(Role::Werewolf);
        let talk = if pack.len() > 1 {
            for wolf in &pack {
                state.table.whisper(wolf, words::PACK_TALK);
            }
            let talk = Discussion::among("pack", pack.clone());
            Some(state.table.discuss(talk, ctx)?)
        } else {
            None
        };
        let mut open = BTreeMap::new();
        for role in Role::ALL {
            match role {
                Role::Werewolf => {
                    for wolf in &pack {
                        state.table.whisper(wolf, words::HUNT);
                    }
                    let voters = state.voters(&pack);
                    let reveal = Reveal::votes_as_cast(pack.clone());
                    let mut hunt = Ballot::new("hunt", words::HUNT, voters, reveal);
                    hunt.settle = settings.settle;
                    hunt.limit = settings.night;
                    open.insert(state.table.ballot(hunt, ctx)?, NightBallot::Hunt);
                }
                Role::Doctor => {
                    for doctor in state.living(role) {
                        state.table.whisper(&doctor, words::PROTECT);
                        let ballot =
                            Self::alone(state, "protect", words::PROTECT, &doctor, settings);
                        let id = state.table.ballot(ballot, ctx)?;
                        open.insert(id, NightBallot::Protect(doctor));
                    }
                }
                Role::Seer => {
                    for seer in state.living(role) {
                        state.table.whisper(&seer, words::CHECK);
                        let ballot = Self::alone(state, "check", words::CHECK, &seer, settings);
                        let id = state.table.ballot(ballot, ctx)?;
                        open.insert(id, NightBallot::Check(seer));
                    }
                }
                Role::Villager => {}
            }
        }
        Ok(Night {
            talk,
            open,
            victim: None,
            safe: BTreeSet::new(),
        })
    }

    /// A ballot for `voter` alone, which closes as soon as it has voted, and
    /// which nobody else learns of.
    fn alone(
        state: &State,
        name: &str,
        question: &str,
        voter: &str,
        settings: &Settings,
    ) -> Ballot {
        let voters = state.voters(&BTreeSet::from([voter.to_owned()]));
        let mut ballot = Ballot::new(name, question, voters, Reveal::Never);
        ballot.decided = Box::new(all_agree);
        ballot.settle = Duration::ZERO;
        ballot.limit = settings.night;
        ballot
    }

    /// One of the night's ballots has closed.
    fn count(&mut self, closed: &Closed, state: &mut State, ctx: &Context) {
        match self.open.remove(&closed.id) {
            Some(NightBallot::Hunt) => {
                let top = most(&closed.votes);
                let choice = top.choose(&mut state.rng);
                if top.len() > 1 {
                    ctx.log(json!({ "tie": { "among": top, "chosen": choice } }));
                }
                self.victim = choice.and_then(chosen).map(str::to_owned);
            }
            Some(NightBallot::Protect(doctor)) => {
                if let Some(player) = closed.winner().and_then(chosen) {
                    state.table.whisper(&doctor, words::protected(player));
                    self.safe.insert(player.to_owned());
                }
            }
            Some(NightBallot::Check(seer)) => {
                if let Some(player) = closed.winner().and_then(chosen) {
                    let side = state.roles[player].side();
                    ctx.log(json!({ "finding": { "seer": seer, "player": player, "side": side } }));
                    state.table.whisper(&seer, words::finding(player, side));
                    let findings = state.findings.entry(seer).or_default();
                    findings.insert(player.to_owned(), side);
                }
            }
            None => {}
        }
    }

    /// Whether every choice has been made.
    fn is_done(&self) -> bool {
        self.open.is_empty()
    }

    /// Ends the night.
    fn resolve(
        self,
        state: &mut State,
        settings: &Settings,
        ctx: &Context,
    ) -> anyhow::Result<AfterNight> {
        if let Some(talk) = &self.talk {
            state.table.close_discussion(talk, ctx);
        }
        let killed = self.victim.filter(|victim| !self.safe.contains(victim));
        state.table.announce(words::morning(killed.as_deref()));
        if let Some(player) = &killed {
            state.kill(player, "killed", ctx);
        }
        Ok(match state.winner() {
            Some(winner) => AfterNight::Over(Over { winner }),
            None => AfterNight::Day(Day::dawn(state, settings, ctx)?),
        })
    }
}

impl Day {
    /// The day after a night.
    fn dawn(state: &mut State, settings: &Settings, ctx: &Context) -> anyhow::Result<Self> {
        ctx.log(json!({ "phase": { "day": state.round } }));
        state.table.announce(words::day(state.round, settings.day));
        let alive = state.alive.clone();
        let talk = Discussion::among("village", alive.clone());
        let talk = state.table.discuss(talk, ctx)?;
        let voters = state.voters(&alive);
        let reveal = Reveal::votes_as_cast(alive);
        let mut banish = Ballot::new("banish", words::BANISH, voters, reveal);
        banish.settle = settings.settle;
        banish.limit = settings.day;
        let ballot = state.table.ballot(banish, ctx)?;
        Ok(Day { talk, ballot })
    }

    /// Ends the day, whose vote has closed.
    fn resolve(
        self,
        closed: &Closed,
        state: &mut State,
        settings: &Settings,
        ctx: &Context,
    ) -> anyhow::Result<AfterDay> {
        state.table.close_discussion(&self.talk, ctx);
        let banished = closed.winner().and_then(chosen);
        state.table.announce(words::evening(banished));
        if let Some(player) = banished {
            state.kill(player, "banished", ctx);
        }
        Ok(match state.winner() {
            Some(winner) => AfterDay::Over(Over { winner }),
            None => AfterDay::Night(Night::fall(state, settings, ctx)?),
        })
    }
}

impl Over {
    /// Says and logs who won, and stops the run. That is at once, so the
    /// last words are in the log and on screen, and no model is called to
    /// answer them.
    fn end(&self, state: &mut State, ctx: &Context) -> anyhow::Result<()> {
        ctx.log(json!({ "outcome": { "won": self.winner, "alive": state.alive } }));
        state.table.announce(words::over(self.winner));
        state.send(ctx)?;
        ctx.stop();
        Ok(())
    }
}

impl Werewolf {
    /// Builds the environment of a game whose players were dealt `deal`.
    ///
    /// # Errors
    ///
    /// When its settings are wrong, it has no first thought to begin the
    /// game with, a player has no role, or the game cannot be played: there
    /// is no werewolf, or the werewolves have won already.
    pub fn build(spec: &ActorSpec, deal: &Deal<Role>) -> anyhow::Result<Box<dyn Actor>> {
        let settings: Settings = serde_json::from_value(Value::Object(spec.settings.clone()))
            .with_context(|| format!("{:?}'s settings", spec.name))?;
        let thoughts = spec.config.actors.get(spec.name).map(|a| &a.thoughts);
        if thoughts.is_none_or(Vec::is_empty) {
            bail!("nothing begins the game: give it thoughts: [start]");
        }
        let mut roles = BTreeMap::new();
        for player in deal.players() {
            let Some(role) = player.role else {
                bail!("{} has no role: players: needs roles:", player.name);
            };
            roles.insert(player.name.clone(), role);
        }
        let seed = settings.seed.unwrap_or_else(|| rand::rng().next_u64());
        let alive: BTreeSet<String> = roles.keys().cloned().collect();
        let state = State {
            table: Table::new(alive.clone()),
            roles,
            alive,
            round: 0,
            findings: BTreeMap::new(),
            seed,
            rng: StdRng::seed_from_u64(seed),
        };
        match state.winner() {
            Some(Side::Villagers) => bail!("there is no werewolf to find"),
            Some(Side::Werewolves) => {
                bail!("there must be more other players than werewolves")
            }
            None => {}
        }
        Ok(Box::new(Werewolf {
            settings,
            game: RefCell::new(Game { state, phase: None }),
        }))
    }

    /// Tells everyone who is playing, and each player its role.
    fn begin(state: &mut State, ctx: &Context) {
        ctx.log(json!({ "seed": state.seed }));
        let players: Vec<String> = state.roles.keys().cloned().collect();
        let counts: Vec<(Role, usize)> = Role::ALL
            .into_iter()
            .map(|role| (role, state.living(role).len()))
            .filter(|(_, count)| *count > 0)
            .collect();
        state.table.announce(words::welcome(&players, &counts));
        let pack = state.living(Role::Werewolf);
        for (player, role) in state.roles.clone() {
            let others: Vec<String> = pack.iter().filter(|p| **p != player).cloned().collect();
            state.table.whisper(&player, words::role(role, &others));
        }
    }
}

#[async_trait(?Send)]
impl Actor for Werewolf {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let Game { state, phase } = &mut *self.game.borrow_mut();
        let settings = &self.settings;
        let heard = state.table.handle(&message, ctx)?;
        let next = match (phase.take(), heard) {
            (None, Heard::Other) if message.is_thought() => {
                Self::begin(state, ctx);
                Some(Phase::Night(Night::fall(state, settings, ctx)?))
            }
            (Some(Phase::Night(mut night)), Heard::BallotClosed(closed)) => {
                night.count(&closed, state, ctx);
                Some(if night.is_done() {
                    night.resolve(state, settings, ctx)?.into()
                } else {
                    Phase::Night(night)
                })
            }
            (Some(Phase::Day(day)), Heard::BallotClosed(closed)) if closed.id == day.ballot => {
                Some(day.resolve(&closed, state, settings, ctx)?.into())
            }
            // Talk, and votes that decide nothing yet, are the table's work.
            (phase, _) => phase,
        };
        *phase = next;
        match phase {
            Some(Phase::Over(over)) => over.end(state, ctx),
            _ => state.send(ctx),
        }
    }
}
