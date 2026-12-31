//! A run's configuration, in YAML.
//!
//! ```yaml
//! name: Adding up       # what a front end calls it
//! defaults:             # merged under every actor's own settings
//!   temperature: 0.8
//! game_rules:           # named text that is the game's, not a player's
//!   rules: You are playing a game.
//! prompts:              # named text, for kinds that build prompts from parts
//!   bold: You are bold.
//! actors:
//!   asker:
//!     kind: asker
//!     thoughts:
//!       - { to: adder, numbers: [2, 3] }
//!   adder:
//!     kind: adder
//!     temperature: 0.2  # any other key is a setting for the kind
//! ```
//!
//! A configuration that comes with an app is a [`BuiltIn`], which never
//! changes. A file made from one says so in `based_on:`, and leaves out the
//! game's rules, which are always the built-in one's.
//!
//! Players can be given by number instead of by name, with a set-up for
//! each role: see [`PlayersConfig`].

use std::path::Path;

use anyhow::{Context as _, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::PlayersConfig;

/// An actor's settings: every key of its configuration but `kind` and
/// `thoughts`. What they mean is up to its kind, which deserializes them
/// into a type of its own; the core never looks inside.
pub type ActorSettings = Map<String, Value>;

/// A run's configuration: its actors, by name, with the settings they
/// share and the named prompts their kinds may use. Unknown top-level
/// fields are an error, so a misspelled one is caught rather than
/// ignored; an actor's unknown settings are its kind's to refuse.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// What to call the configuration, for people to read, such as
    /// `Werewolf (two models)`. A front end without one shows its file's
    /// name instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The id of the [`BuiltIn`] this was made from, if any: the one that
    /// has its [`game_rules`](Self::game_rules), and to restore it to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<String>,
    /// Settings every actor shares, merged key by key under its own:
    /// where an actor gives a key itself, its own value wins.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub defaults: ActorSettings,
    /// Named pieces of text like the [`prompts`](Self::prompts), and used
    /// in the same way, that are part of the game, such as its rules,
    /// rather than of how an actor plays it. A front end neither shows
    /// them nor lets the reader change them.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub game_rules: IndexMap<String, String>,
    /// Named pieces of text, such as the parts of a prompt, for kinds that
    /// refer to them by name, in the file's order.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub prompts: IndexMap<String, String>,
    /// Actors given by number, who are named, and dealt any roles, when an
    /// episode is built. See [`with_deal`](Self::with_deal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<PlayersConfig>,
    /// The other actors in the run, all of them if there are no `players:`,
    /// by the name others send to them by, in the order the file gives them,
    /// which is the order a front end lists them in.
    pub actors: IndexMap<String, ActorConfig>,
}

/// One actor's configuration: what kind it is, what it starts with, and
/// its settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActorConfig {
    /// Which kind of actor: a name the program running the actors knows,
    /// such as the Adder app's `asker` and `adder`.
    pub kind: String,
    /// Inception: the thoughts the actor finds on its queue at the start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thoughts: Vec<Value>,
    /// Every other key: settings for its kind. See
    /// [`Config::settings`] for them merged with the defaults.
    #[serde(flatten)]
    pub settings: ActorSettings,
}

impl Config {
    /// The settings of the actor named `name`: its own, merged key by key
    /// over [`defaults`](Self::defaults). `None` when `actors:` has no such
    /// actor.
    pub fn settings(&self, name: &str) -> Option<ActorSettings> {
        let actor = self.actors.get(name)?;
        let mut merged = self.defaults.clone();
        merged.extend(actor.settings.clone());
        Some(merged)
    }

    /// The text called `name`, among the prompts or the game's rules.
    pub fn prompt(&self, name: &str) -> Option<&String> {
        self.game_rules.get(name).or_else(|| self.prompts.get(name))
    }

    /// The configuration written in `text`, as YAML. One that is based on a
    /// built-in configuration needs [`from_yaml_with`](Self::from_yaml_with).
    ///
    /// # Errors
    ///
    /// When `text` is not YAML or not a configuration, such as one with
    /// an unknown field.
    pub fn from_yaml(text: &str) -> anyhow::Result<Self> {
        Self::from_yaml_with(text, &[])
    }

    /// The configuration written in `text`, as YAML, with the game's rules
    /// of the one of `built_in` it is based on, if it is.
    ///
    /// # Errors
    ///
    /// When `text` is not YAML or not a configuration; when it is based on
    /// none of `built_in`; or when it has game rules, or a prompt called
    /// what a game rule is, although another configuration gives them.
    pub fn from_yaml_with(text: &str, built_in: &[BuiltIn]) -> anyhow::Result<Self> {
        let mut config: Self = serde_yaml_ng::from_str(text)?;
        if let Some(id) = &config.based_on {
            let Some(base) = built_in.iter().find(|b| b.id == id) else {
                bail!("based_on: names {id:?}, which is no configuration that comes with this app");
            };
            if !config.game_rules.is_empty() {
                bail!("game_rules: are those of {id}, and cannot be given here");
            }
            config.game_rules = base.config()?.game_rules;
        }
        if let Some(name) = config
            .game_rules
            .keys()
            .find(|name| config.prompts.contains_key(*name))
        {
            bail!("prompts: has {name:?}, which is one of the game's rules");
        }
        Ok(config)
    }

    /// The configuration in the YAML file at `path`, which may be based on
    /// one of `built_in`.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not a configuration. The error
    /// names the file.
    pub fn load(path: &Path, built_in: &[BuiltIn]) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_yaml_with(&text, built_in)
            .with_context(|| format!("{} is not a Free Agent configuration", path.display()))
    }

    /// The configuration as YAML, for a file of its own: without the game's
    /// rules, if it is based on a configuration that has them.
    ///
    /// # Errors
    ///
    /// When a setting has no YAML form.
    pub fn to_yaml(&self) -> anyhow::Result<String> {
        let mut config = self.clone();
        if config.based_on.is_some() {
            config.game_rules.clear();
        }
        Ok(serde_yaml_ng::to_string(&config)?)
    }
}

/// A configuration that comes with an app, from a file in its source. It
/// never changes: an edited one is saved as a file of the reader's own.
#[derive(Clone, Copy, Debug)]
pub struct BuiltIn {
    /// What `based_on:` calls it, such as `werewolf/two-models`.
    pub id: &'static str,
    /// The file's text.
    pub yaml: &'static str,
}

impl BuiltIn {
    /// The configuration, based on itself.
    ///
    /// # Errors
    ///
    /// When the file is not a configuration, which its app's tests rule out.
    pub fn config(&self) -> anyhow::Result<Config> {
        let mut config = Config::from_yaml(self.yaml).with_context(|| self.id)?;
        config.based_on = Some(self.id.to_owned());
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{BuiltIn, Config};

    const YAML: &str = "
name: A game
defaults:
  temperature: 0.8
  model: { model: small }
game_rules:
  rules: Play fair.
prompts:
  bold: Be bold.
actors:
  a: { kind: k, temperature: 0.2, colour: red }
  b: { kind: k, thoughts: [go] }
";

    #[test]
    fn an_actors_own_settings_win_over_the_defaults() {
        let config = Config::from_yaml(YAML).unwrap();
        let a = config.settings("a").unwrap();
        assert_eq!(a["temperature"], json!(0.2));
        assert_eq!(a["model"], json!({ "model": "small" }));
        assert_eq!(a["colour"], json!("red"));
        let b = config.settings("b").unwrap();
        assert_eq!(b["temperature"], json!(0.8));
        assert!(!b.contains_key("thoughts") && !b.contains_key("kind"));
        assert_eq!(config.actors["b"].thoughts, [json!("go")]);
        assert!(config.settings("c").is_none());
        assert_eq!(config.prompt("rules").unwrap(), "Play fair.");
        assert_eq!(config.prompt("bold").unwrap(), "Be bold.");
        assert_eq!(config.prompt("shy"), None);
    }

    #[test]
    fn merging_is_key_by_key_not_deep() {
        let config = Config::from_yaml(
            "defaults: { model: { model: small, endpoint: e } }\nactors: { a: { kind: k, model: { model: big } } }",
        )
        .unwrap();
        assert_eq!(
            config.settings("a").unwrap()["model"],
            json!({ "model": "big" })
        );
    }

    #[test]
    fn unknown_top_level_fields_are_refused() {
        assert!(Config::from_yaml("actors: {}\ndefualts: {}").is_err());
    }

    #[test]
    fn actors_keep_the_files_order_through_json_and_back_to_yaml() {
        let config = Config::from_yaml(
            "actors: { host: { kind: k, tools: [t], prompt: [p] }, alice: { kind: k } }",
        )
        .unwrap();
        // The way it goes to the front end, back, and into the file.
        let json = serde_json::to_value(&config).unwrap();
        let back: Config = serde_json::from_value(json).unwrap();
        let names: Vec<&String> = back.actors.keys().collect();
        assert_eq!(names, ["host", "alice"]);
        assert_eq!(
            serde_yaml_ng::to_string(&back).unwrap(),
            "actors:\n  host:\n    kind: k\n    tools:\n    - t\n    prompt:\n    - p\n  alice:\n    kind: k\n"
        );
    }

    const GAME: &[BuiltIn] = &[BuiltIn {
        id: "game",
        yaml: YAML,
    }];

    #[test]
    fn a_file_made_from_a_built_in_configuration_leaves_the_rules_to_it() {
        let mut config = GAME[0].config().unwrap();
        config.prompts["bold"] = "Be bolder.".into();
        let yaml = config.to_yaml().unwrap();
        assert!(yaml.contains("based_on: game") && !yaml.contains("Play fair"));
        assert_eq!(Config::from_yaml_with(&yaml, GAME).unwrap(), config);
        // One based on none is written whole.
        let whole = Config::from_yaml(YAML).unwrap();
        assert!(whole.to_yaml().unwrap().contains("Play fair"));
    }

    #[test]
    fn a_file_cannot_change_the_rules_of_what_it_is_based_on() {
        let refused = |yaml: &str| {
            let error = Config::from_yaml_with(yaml, GAME).unwrap_err();
            error.to_string()
        };
        let rules = "based_on: game\ngame_rules: { rules: Cheat. }\nactors: {}";
        assert!(refused(rules).contains("game_rules"));
        let prompt = "based_on: game\nprompts: { rules: Cheat. }\nactors: {}";
        assert!(refused(prompt).contains("rules"));
        assert!(refused("based_on: chess\nactors: {}").contains("chess"));
    }

    #[test]
    fn writes_back_what_it_read() {
        let config = Config::from_yaml(YAML).unwrap();
        let again = Config::from_yaml(&serde_yaml_ng::to_string(&config).unwrap()).unwrap();
        assert_eq!(again, config);
        assert_eq!(again.name.as_deref(), Some("A game"));
    }
}
