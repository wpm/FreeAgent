//! A run's configuration, in YAML.
//!
//! ```yaml
//! name: Adding up       # what a front end calls it
//! defaults:             # merged under every actor's own settings
//!   temperature: 0.8
//! prompts:              # named text, for kinds that build prompts from parts
//!   rules: You are playing a game.
//! fixed_prompts: [rules]  # the game's own, which a front end does not show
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
//! Players can be given by number instead of by name, with a set-up for
//! each role: see [`PlayersConfig`].

use std::collections::BTreeSet;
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
    /// Settings every actor shares, merged key by key under its own:
    /// where an actor gives a key itself, its own value wins.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub defaults: ActorSettings,
    /// Named pieces of text, such as the parts of a prompt, for kinds that
    /// refer to them by name, in the file's order.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub prompts: IndexMap<String, String>,
    /// The names of the [`prompts`](Self::prompts) that are part of the
    /// game, such as its rules, rather than of how an actor plays it. A
    /// front end neither shows them nor lets the reader change them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fixed_prompts: BTreeSet<String>,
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

    /// The configuration written in `text`, as YAML.
    ///
    /// # Errors
    ///
    /// When `text` is not YAML or not a configuration, such as one with
    /// an unknown field, or when `fixed_prompts:` names a prompt that
    /// `prompts:` lacks.
    pub fn from_yaml(text: &str) -> anyhow::Result<Self> {
        let config: Self = serde_yaml_ng::from_str(text)?;
        // Unnoticed, a misspelled name would leave the prompt open to edits.
        for name in &config.fixed_prompts {
            if !config.prompts.contains_key(name) {
                bail!("fixed_prompts: names {name:?}, which prompts: lacks");
            }
        }
        Ok(config)
    }

    /// The configuration in the YAML file at `path`.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not a configuration. The error
    /// names the file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_yaml(&text)
            .with_context(|| format!("{} is not a Free Agent configuration", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Config;

    const YAML: &str = "
name: A game
defaults:
  temperature: 0.8
  model: { model: small }
prompts:
  rules: Play fair.
fixed_prompts: [rules]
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
        assert_eq!(config.prompts["rules"], "Play fair.");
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

    #[test]
    fn a_fixed_prompt_must_be_one_of_the_prompts() {
        let yaml =
            |fixed| format!("prompts: {{ rules: R }}\nfixed_prompts: [{fixed}]\nactors: {{}}");
        let config = Config::from_yaml(&yaml("rules")).unwrap();
        assert!(config.fixed_prompts.contains("rules"));
        let error = Config::from_yaml(&yaml("rulse")).unwrap_err().to_string();
        assert!(error.contains("rulse"), "{error}");
    }

    #[test]
    fn writes_back_what_it_read() {
        let config = Config::from_yaml(YAML).unwrap();
        let again = Config::from_yaml(&serde_yaml_ng::to_string(&config).unwrap()).unwrap();
        assert_eq!(again, config);
        assert_eq!(again.name.as_deref(), Some("A game"));
    }
}
