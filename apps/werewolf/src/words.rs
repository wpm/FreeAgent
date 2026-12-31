//! What the environment says. It is the game's own voice, so it is fixed
//! here, unlike the players' prompts, which are configuration.

use std::time::Duration;

use crate::{Role, Side};

/// `names` as a list: `Alice, Bob and Carol`.
pub(crate) fn list(names: &[String]) -> String {
    match names {
        [] => "nobody".into(),
        [only] => only.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// How long `limit` leaves, or nothing when there is no limit.
fn within(what: &str, limit: Option<Duration>) -> String {
    limit.map_or_else(String::new, |limit| {
        format!(
            " {what} ends in {} at the latest.",
            humantime::format_duration(limit)
        )
    })
}

/// The start of the game, with how many players have each role.
pub(crate) fn welcome(players: &[String], roles: &[(Role, usize)]) -> String {
    let roles: Vec<String> = roles
        .iter()
        .map(|(role, count)| format!("{count} {}", role.title(*count)))
        .collect();
    format!(
        "This is a game of Werewolf. The players are {}. Among them are {}.",
        list(players),
        list(&roles)
    )
}

/// What a player is told of its role. `pack` is the other werewolves.
pub(crate) fn role(role: Role, pack: &[String]) -> String {
    match role {
        Role::Werewolf => match pack {
            [] => "You are a werewolf, and the only one.".into(),
            [other] => format!("You are a werewolf. The other werewolf is {other}."),
            others => format!(
                "You are a werewolf. The other werewolves are {}.",
                list(others)
            ),
        },
        Role::Doctor => "You are a doctor.".into(),
        Role::Seer => "You are a seer.".into(),
        Role::Villager => "You are a villager.".into(),
    }
}

/// Where the game is, for whoever watches it: `turn` is a night with the
/// day after it, and `phase` which of them it is.
pub(crate) fn status(turn: u32, phase: &str) -> String {
    format!("Turn {turn} · {phase}")
}

/// Nightfall.
pub(crate) fn night(round: u32, limit: Option<Duration>) -> String {
    format!("Night {round} falls.{}", within("The night", limit))
}

/// The werewolves may talk.
pub(crate) const PACK_TALK: &str =
    "You may talk with the other werewolves. Nobody else can hear you.";

/// The question of the werewolves' ballot.
pub(crate) const HUNT: &str = "Whom do the werewolves kill tonight?";

/// The question of a doctor's ballot.
pub(crate) const PROTECT: &str = "Whom do you protect from the werewolves tonight?";

/// The question of a seer's ballot.
pub(crate) const CHECK: &str = "Whose side do you learn tonight?";

/// What a doctor has chosen.
pub(crate) fn protected(player: &str) -> String {
    format!("You protect {player} tonight.")
}

/// What a seer learns.
pub(crate) fn finding(player: &str, side: Side) -> String {
    match side {
        Side::Werewolves => format!("{player} is a werewolf."),
        Side::Villagers => format!("{player} is not a werewolf."),
    }
}

/// Who died in the night.
pub(crate) fn morning(killed: Option<&str>) -> String {
    match killed {
        Some(player) => format!("{player} was killed in the night."),
        None => "Nobody was killed in the night.".into(),
    }
}

/// Daybreak.
pub(crate) fn day(round: u32, limit: Option<Duration>) -> String {
    format!(
        "Day {round} begins. Everyone may talk and vote. {BANISH}{}",
        within("The day", limit)
    )
}

/// The question of the day's ballot.
pub(crate) const BANISH: &str = "Whom does the village banish?";

/// How the day's vote went.
pub(crate) fn evening(banished: Option<&str>) -> String {
    match banished {
        Some(player) => format!("The village banishes {player}."),
        None => "The village banishes nobody.".into(),
    }
}

/// A dead player's last message.
pub(crate) const DEAD: &str = "You are dead, and out of the game.";

/// The end of the game.
pub(crate) fn over(winner: Side) -> String {
    match winner {
        Side::Villagers => "The last werewolf is dead. The villagers win.".into(),
        Side::Werewolves => {
            "The werewolves are as many as everyone else. The werewolves win.".into()
        }
    }
}
