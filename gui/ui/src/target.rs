//! Whose settings a row of the configuration's tab edits, and how.

use free_agent_types::{ActorSettings, Block, Config};
use serde_json::Value;

/// A set of settings in a configuration.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Its `defaults:`.
    Defaults,
    /// What its `players:` share.
    Players,
    /// One block of a role's, by the role's name and the block's place.
    Block(String, usize),
    /// The actor of this name.
    Actor(String),
}

/// One row: what it edits, and how it is labelled.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What the row edits.
    pub target: Target,
    /// Its name.
    pub label: String,
    /// The kind of actor it has settings for, if it says.
    pub kind: String,
}

/// Every row of `config`: what all actors share, what the players share,
/// each role or each of its blocks if it has several, and each actor with a
/// name, in the file's order.
pub fn rows(config: &Config) -> Vec<Row> {
    let row = |target, label: &str, kind: &str| Row {
        target,
        label: label.to_owned(),
        kind: kind.to_owned(),
    };
    let kind = |settings: &ActorSettings| {
        settings
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let mut rows = vec![row(Target::Defaults, "defaults:", "")];
    if let Some(players) = &config.players {
        let shared = kind(&players.settings);
        rows.push(row(Target::Players, "players:", &shared));
        for (role, blocks) in &players.roles {
            let blocks = blocks.as_slice();
            for (i, block) in blocks.iter().enumerate() {
                let label = match blocks.len() {
                    1 => role.clone(),
                    n => format!("{role} ({} of {n})", i + 1),
                };
                rows.push(row(
                    Target::Block(role.clone(), i),
                    &label,
                    &kind(&block.settings),
                ));
            }
        }
    }
    for (name, actor) in &config.actors {
        rows.push(row(Target::Actor(name.clone()), name, &actor.kind));
    }
    rows
}

/// The labels of the actors and roles that are built from the prompt called
/// `name`.
pub fn users(config: &Config, name: &str) -> Vec<String> {
    let roles = config.players.as_ref().is_some_and(|p| !p.roles.is_empty());
    rows(config)
        .into_iter()
        .filter(|row| match row.target {
            Target::Defaults => false,
            // With roles, no player has only what all players share.
            Target::Players => !roles,
            Target::Block(..) | Target::Actor(_) => true,
        })
        .filter(|row| row.target.prompts(config).iter().any(|p| p == name))
        .map(|row| row.label)
        .collect()
}

/// Those of `names` that name prompts of `config`'s the reader may see and
/// change: not the game's own.
pub fn editable(config: &Config, names: impl IntoIterator<Item = String>) -> Vec<String> {
    let names = names.into_iter();
    names
        .filter(|name| !config.fixed_prompts.contains(name))
        .collect()
}

/// `text` as a prompt is kept: without spaces at the ends of its lines,
/// which nobody can see, and which YAML cannot write as a block of text.
pub fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    lines.join("\n")
}

fn block<'a>(config: &'a Config, role: &str, i: usize) -> Option<&'a Block> {
    config.players.as_ref()?.roles.get(role)?.as_slice().get(i)
}

fn block_mut<'a>(config: &'a mut Config, role: &str, i: usize) -> Option<&'a mut Block> {
    config
        .players
        .as_mut()?
        .roles
        .get_mut(role)?
        .as_mut_slice()
        .get_mut(i)
}

impl Target {
    /// What `key` is set to here in `config`, if it is.
    pub fn get<'a>(&self, config: &'a Config, key: &str) -> Option<&'a Value> {
        match self {
            Target::Defaults => Some(&config.defaults),
            Target::Players => config.players.as_ref().map(|players| &players.settings),
            Target::Block(role, i) => block(config, role, *i).map(|block| &block.settings),
            Target::Actor(name) => config.actors.get(name).map(|actor| &actor.settings),
        }?
        .get(key)
    }

    /// Sets `key` to `value` here in `config`, or removes it for `None`.
    pub fn set(&self, config: &mut Config, key: &str, value: Option<Value>) {
        let settings = match self {
            Target::Defaults => Some(&mut config.defaults),
            Target::Players => config.players.as_mut().map(|players| &mut players.settings),
            Target::Block(role, i) => block_mut(config, role, *i).map(|block| &mut block.settings),
            Target::Actor(name) => config.actors.get_mut(name).map(|actor| &mut actor.settings),
        };
        if let Some(settings) = settings {
            match value {
                Some(value) => settings.insert(key.to_owned(), value),
                None => settings.remove(key),
            };
        }
    }

    /// Whether this has a number of players.
    pub fn counts(&self) -> bool {
        matches!(self, Target::Players | Target::Block(..))
    }

    /// How many players this is for in `config`; `None` for a block that
    /// has the players left over.
    pub fn count(&self, config: &Config) -> Option<usize> {
        match self {
            Target::Players => config.players.as_ref().map(|players| players.count),
            Target::Block(role, i) => block(config, role, *i)?.count,
            Target::Defaults | Target::Actor(_) => None,
        }
    }

    /// Sets how many players this is for in `config`. `None` gives a block
    /// the players left over, and changes nothing for all the players.
    pub fn set_count(&self, config: &mut Config, count: Option<usize>) {
        match (self, count) {
            (Target::Players, Some(count)) => {
                if let Some(players) = &mut config.players {
                    players.count = count;
                }
            }
            (Target::Block(role, i), count) => {
                if let Some(block) = block_mut(config, role, *i) {
                    block.count = count;
                }
            }
            (Target::Players, None) | (Target::Defaults | Target::Actor(_), _) => {}
        }
    }

    /// The names of the prompts that actors with these settings are built
    /// from, in order: their own, or else those of the settings under them.
    pub fn prompts(&self, config: &Config) -> Vec<String> {
        let under: &[Target] = match self {
            Target::Defaults => &[],
            Target::Players | Target::Actor(_) => &[Target::Defaults],
            Target::Block(..) => &[Target::Players, Target::Defaults],
        };
        std::iter::once(self)
            .chain(under)
            .find_map(|target| target.get(config, "prompt"))
            .and_then(|prompt| serde_json::from_value(prompt.clone()).ok())
            .unwrap_or_default()
    }

    /// Where a setting comes from when this has none of its own.
    pub fn otherwise(&self) -> &'static str {
        match self {
            Target::Defaults => "Default model",
            Target::Players | Target::Actor(_) => "From defaults",
            Target::Block(..) => "From players",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const YAML: &str = "\
players:
  count: 7
  kind: llm
  roles:
    wolf:
    - count: 1
    - count: 1
      kind: other
    villager:
      temperature: 0.5
actors:
  environment:
    kind: game
";

    #[test]
    fn a_row_for_the_players_and_for_each_role_or_each_of_its_blocks() {
        let config = Config::from_yaml(YAML).unwrap();
        let rows: Vec<(String, String)> = rows(&config)
            .into_iter()
            .map(|r| (r.label, r.kind))
            .collect();
        let expected = [
            ("defaults:", ""),
            ("players:", "llm"),
            ("wolf (1 of 2)", ""),
            ("wolf (2 of 2)", "other"),
            ("villager", ""),
            ("environment", "game"),
        ];
        assert_eq!(rows, expected.map(|(l, k)| (l.to_owned(), k.to_owned())));
    }

    #[test]
    fn a_row_names_the_prompts_its_actors_are_built_from_and_a_prompt_its_users() {
        let config = Config::from_yaml(
            "
defaults: { prompt: [basic] }
prompts: { basic: B, rules: R, wolf: W, loner: L, unused: U }
players:
  count: 7
  kind: llm
  prompt: [rules]
  roles:
    wolf: [{ count: 1, prompt: [rules, wolf] }, { count: 1, prompt: [wolf, loner] }]
    villager:
actors:
  host: { kind: llm, prompt: [rules] }
  guest: { kind: llm }
",
        )
        .unwrap();
        let wolf = |i| Target::Block("wolf".into(), i).prompts(&config);
        assert_eq!(wolf(0), ["rules", "wolf"]);
        assert_eq!(wolf(1), ["wolf", "loner"]);
        assert_eq!(
            Target::Block("villager".into(), 0).prompts(&config),
            ["rules"]
        );
        assert_eq!(Target::Actor("guest".into()).prompts(&config), ["basic"]);
        assert_eq!(
            users(&config, "rules"),
            ["wolf (1 of 2)", "villager", "host"]
        );
        assert_eq!(users(&config, "wolf"), ["wolf (1 of 2)", "wolf (2 of 2)"]);
        assert_eq!(users(&config, "basic"), ["guest"]);
        assert!(users(&config, "unused").is_empty());

        let plain = "defaults: {}\nplayers: { count: 2, kind: llm, prompt: [rules] }\nactors: {}";
        let plain = Config::from_yaml(plain).unwrap();
        assert_eq!(users(&plain, "rules"), ["players:"]);
    }

    #[test]
    fn the_games_own_prompts_are_not_for_the_reader() {
        let config = Config::from_yaml(
            "prompts: { rules: R, wolf: W }\nfixed_prompts: [rules]\nactors: { a: { kind: llm, prompt: [rules, wolf] } }",
        )
        .unwrap();
        let all = Target::Actor("a".into()).prompts(&config);
        assert_eq!(all, ["rules", "wolf"]);
        assert_eq!(editable(&config, all), ["wolf"]);
    }

    #[test]
    fn a_tidy_prompt_keeps_its_lines_and_indents() {
        assert_eq!(
            tidy("One  \n  - two\t\n\nthree\n"),
            "One\n  - two\n\nthree\n"
        );
    }

    #[test]
    fn an_edit_changes_its_own_place_and_nothing_else() {
        let mut config = Config::from_yaml(YAML).unwrap();
        let second = Target::Block("wolf".into(), 1);
        second.set(&mut config, "temperature", Some(json!(0.1)));
        second.set_count(&mut config, Some(3));
        Target::Block("villager".into(), 0).set(&mut config, "temperature", None);
        Target::Players.set_count(&mut config, Some(9));
        Target::Players.set_count(&mut config, None);
        assert_eq!(second.get(&config, "temperature"), Some(&json!(0.1)));
        assert_eq!(
            serde_yaml_ng::to_string(&config).unwrap(),
            "\
players:
  count: 9
  kind: llm
  roles:
    wolf:
    - count: 1
    - count: 3
      kind: other
      temperature: 0.1
    villager: {}
actors:
  environment:
    kind: game
"
        );
        second.set_count(&mut config, None);
        assert_eq!(second.count(&config), None);
    }
}
