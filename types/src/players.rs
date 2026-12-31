//! Players given by number: how a configuration describes them, and who was
//! dealt what in one episode.

use anyhow::{Context as _, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::{ActorConfig, ActorSettings, Config};

/// A configuration's `players:`: how many there are, the settings they
/// share, and a set-up for each role. It never says who has which role:
/// that is dealt at random for every episode (see [`Dealt`]).
///
/// ```yaml
/// players:
///   count: 7
///   kind: llm                   # settings every role shares
///   tools: [speak, vote]
///   roles:
///     werewolf:                 # its two players differ
///       - { count: 1, prompt: [rules, werewolf, bold] }
///       - { count: 1, prompt: [rules, werewolf, quiet] }
///     seer: { count: 1, prompt: [rules, seer] }
///     villager: { prompt: [rules, villager] }   # no count: the rest
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayersConfig {
    /// How many players there are.
    pub count: usize,
    /// Every key but `count` and `roles`: an actor's settings, its `kind`
    /// and its `thoughts`, for every player.
    #[serde(flatten)]
    pub settings: ActorSettings,
    /// What each role adds, by its name, in the file's order. Without
    /// roles, all the players are alike.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub roles: IndexMap<String, Blocks>,
}

/// One role's settings, in one block or several.
#[derive(Clone, Debug, PartialEq)]
pub enum Blocks {
    /// One block, which all the role's players share.
    One(Block),
    /// A list of blocks, so players with one role can differ.
    Several(Vec<Block>),
}

/// Settings for some of a role's players.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// How many players get it. One block of all the roles' may leave this
    /// out, and takes the players left over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    /// Every other key: settings that win over those the players share.
    #[serde(flatten)]
    pub settings: ActorSettings,
}

impl Blocks {
    /// The blocks, whichever way they are written.
    pub fn as_slice(&self) -> &[Block] {
        match self {
            Blocks::One(block) => std::slice::from_ref(block),
            Blocks::Several(blocks) => blocks,
        }
    }

    /// The blocks, to change.
    pub fn as_mut_slice(&mut self) -> &mut [Block] {
        match self {
            Blocks::One(block) => std::slice::from_mut(block),
            Blocks::Several(blocks) => blocks,
        }
    }
}

impl Serialize for Blocks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Blocks::One(block) => block.serialize(serializer),
            Blocks::Several(blocks) => blocks.serialize(serializer),
        }
    }
}

/// By hand rather than as an untagged enum, whose errors say only that
/// nothing matched.
impl<'de> Deserialize<'de> for Blocks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::Array(_) => serde_json::from_value(value).map(Blocks::Several),
            // `villager:` with nothing after it adds no settings.
            Value::Null => Ok(Blocks::One(Block::default())),
            _ => serde_json::from_value(value).map(Blocks::One),
        }
        .map_err(serde::de::Error::custom)
    }
}

/// What one player was dealt. `R` is the game's own type of role; in a log
/// it is the role's name, as the configuration writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dealt<R = String> {
    /// The player's name.
    pub name: String,
    /// Its role, unless the players have none.
    #[serde(default = "none", skip_serializing_if = "Option::is_none")]
    pub role: Option<R>,
    /// Which of the role's blocks it has, counting from 0.
    #[serde(default)]
    pub block: usize,
}

fn none<R>() -> Option<R> {
    None
}

impl Config {
    /// This configuration with its `players:` turned into ordinary actors,
    /// as `deal` has them, after those it names itself. An actor's settings
    /// are those the players share, with its role's own over them, key by
    /// key.
    ///
    /// # Errors
    ///
    /// When `deal` names a role or a block the configuration lacks, or a
    /// player an actor already has the name of; or when a player has no
    /// `kind`, or its `kind` or `thoughts` make no sense.
    pub fn with_deal(&self, deal: &[Dealt]) -> anyhow::Result<Config> {
        let mut config = Config {
            players: None,
            ..self.clone()
        };
        let Some(players) = &self.players else {
            if deal.is_empty() {
                return Ok(config);
            }
            bail!("players were dealt, but the configuration has no players:");
        };
        for dealt in deal {
            let mut settings = players.settings.clone();
            if let Some(role) = &dealt.role {
                let block = players
                    .roles
                    .get(role)
                    .and_then(|blocks| blocks.as_slice().get(dealt.block))
                    .with_context(|| {
                        format!(
                            "{} was dealt block {} of role {role:?}, which players: lacks",
                            dealt.name, dealt.block
                        )
                    })?;
                settings.extend(block.settings.clone());
            }
            let who = || match &dealt.role {
                Some(role) => format!("a player with role {role:?}"),
                None => "a player".to_owned(),
            };
            let actor = actor(settings).with_context(who)?;
            if config.actors.insert(dealt.name.clone(), actor).is_some() {
                bail!("two actors are named {:?}", dealt.name);
            }
        }
        Ok(config)
    }

    /// Where the settings of the actor called `name` are, to change: its
    /// own, or if it is one of the players in `deal`, those of its role's
    /// block, or of all the players if they have no roles. `None` when
    /// there is no such actor.
    pub fn settings_mut(&mut self, name: &str, deal: &[Dealt]) -> Option<&mut ActorSettings> {
        if let Some(actor) = self.actors.get_mut(name) {
            return Some(&mut actor.settings);
        }
        let dealt = deal.iter().find(|dealt| dealt.name == name)?;
        let players = self.players.as_mut()?;
        let Some(role) = &dealt.role else {
            return Some(&mut players.settings);
        };
        let blocks = players.roles.get_mut(role)?.as_mut_slice();
        Some(&mut blocks.get_mut(dealt.block)?.settings)
    }
}

/// An actor from all its keys, `kind` and `thoughts` among them.
fn actor(settings: Map<String, Value>) -> anyhow::Result<ActorConfig> {
    if !settings.contains_key("kind") {
        bail!("it has no kind: give one under players:, or to the role");
    }
    Ok(serde_json::from_value(Value::Object(settings))?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const YAML: &str = "\
defaults:
  temperature: 1.0
  max_tokens: 100
  size: 1
players:
  count: 4
  kind: k
  temperature: 0.5
  max_tokens: 200
  thoughts:
  - go
  roles:
    wolf:
    - count: 1
      max_tokens: 300
    - count: 1
      kind: other
    villager:
      prompt:
      - rules
actors:
  environment:
    kind: game
";

    fn dealt(name: &str, role: &str, block: usize) -> Dealt {
        Dealt {
            name: name.into(),
            role: Some(role.into()),
            block,
        }
    }

    #[test]
    fn settings_are_merged_defaults_then_players_then_the_roles_own() {
        let config = Config::from_yaml(YAML).unwrap();
        let deal = [
            dealt("Alice", "villager", 0),
            dealt("Bob", "wolf", 1),
            dealt("Carol", "wolf", 0),
        ];
        let config = config.with_deal(&deal).unwrap();
        assert!(config.players.is_none());
        assert_eq!(
            config.actors.keys().collect::<Vec<_>>(),
            ["environment", "Alice", "Bob", "Carol"]
        );
        let settings = |name| Value::Object(config.settings(name).unwrap());
        assert_eq!(
            settings("Alice"),
            json!({ "temperature": 0.5, "max_tokens": 200, "size": 1, "prompt": ["rules"] })
        );
        assert_eq!(settings("Carol")["max_tokens"], 300);
        assert_eq!(settings("Carol")["temperature"], 0.5);
        assert_eq!(config.actors["Carol"].kind, "k");
        assert_eq!(config.actors["Bob"].kind, "other");
        assert_eq!(config.actors["Bob"].thoughts, [json!("go")]);
    }

    #[test]
    fn players_are_written_back_as_they_were() {
        let config = Config::from_yaml(YAML).unwrap();
        // The way it goes to the front end, back, and into the file.
        let json = serde_json::to_value(&config).unwrap();
        let back: Config = serde_json::from_value(json).unwrap();
        assert_eq!(serde_yaml_ng::to_string(&back).unwrap(), YAML);
    }

    #[test]
    fn errors_say_what_is_wrong() {
        let config = Config::from_yaml(YAML).unwrap();
        for (config, deal, expected) in [
            (&config, dealt("Alice", "witch", 0), "\"witch\""),
            (&config, dealt("Alice", "wolf", 2), "block 2"),
            (&config, dealt("environment", "wolf", 0), "two actors"),
            (
                &Config::from_yaml("actors: {}").unwrap(),
                dealt("Alice", "wolf", 0),
                "no players:",
            ),
            (
                &Config::from_yaml("players: { count: 1, roles: { wolf: } }\nactors: {}").unwrap(),
                dealt("Alice", "wolf", 0),
                "no kind",
            ),
        ] {
            let error = format!("{:#}", config.with_deal(&[deal]).unwrap_err());
            assert!(error.contains(expected), "{error}");
        }
        let error = Config::from_yaml(
            "players: { count: 1, roles: { wolf: { count: many } } }\nactors: {}",
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("many"), "{error:#}");
    }

    #[test]
    fn a_deal_in_a_log_leaves_out_what_there_is_none_of() {
        let plain = Dealt::<String> {
            name: "Alice".into(),
            role: None,
            block: 0,
        };
        let json = serde_json::to_value(&plain).unwrap();
        assert_eq!(json, json!({ "name": "Alice", "block": 0 }));
        assert_eq!(serde_json::from_value::<Dealt>(json).unwrap(), plain);
    }
}
