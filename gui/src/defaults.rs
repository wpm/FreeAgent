//! The configurations that come with the app: every app's own, built in
//! from its source, so nothing can change them.

use anyhow::Context as _;
use free_agent::{BuiltIn, Config};
use serde::Serialize;

/// The one the app starts with, until the reader loads another.
const FIRST: &str = "werewolf/seven-players";

/// Every app's, in the order the menu lists them.
const APPS: [&[BuiltIn]; 3] = [
    free_agent_werewolf::DEFAULTS,
    free_agent_twenty_questions::DEFAULTS,
    free_agent_adder::DEFAULTS,
];

/// All of them.
pub fn all() -> Vec<BuiltIn> {
    APPS.concat()
}

/// The one called `id`.
pub fn get(id: &str) -> anyhow::Result<Config> {
    let found = all().into_iter().find(|b| b.id == id);
    found
        .with_context(|| format!("no configuration that comes with the app is called {id:?}"))?
        .config()
}

/// The one the app starts with.
pub fn first() -> anyhow::Result<Config> {
    get(FIRST)
}

/// Whether `text` is a default configuration's file, as in the source of
/// the apps, which the app must not write over. Nothing else has game rules
/// of its own.
pub fn is_file_of_one(text: &str) -> bool {
    all().iter().any(|b| b.yaml == text)
        || Config::from_yaml(text).is_ok_and(|config| !config.game_rules.is_empty())
}

/// One of them, for the window.
#[derive(Serialize)]
pub struct Default {
    id: &'static str,
    config: Config,
}

/// All of them, for the window, which restores an edited configuration to
/// the one it is based on.
#[tauri::command]
pub fn defaults() -> Result<Vec<Default>, String> {
    let default = |b: &BuiltIn| {
        Ok(Default {
            id: b.id,
            config: b.config()?,
        })
    };
    let all: anyhow::Result<_> = all().iter().map(default).collect();
    all.map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::kinds;

    #[test]
    fn every_default_can_be_played_and_has_its_own_id_and_name() {
        first().unwrap();
        let (mut ids, mut names) = (HashSet::new(), HashSet::new());
        for default in all() {
            let config = default.config().unwrap();
            kinds::check(&config).unwrap();
            assert!(ids.insert(default.id), "{}", default.id);
            assert!(
                names.insert(config.name.expect(default.id)),
                "{}",
                default.id
            );
        }
    }
}
