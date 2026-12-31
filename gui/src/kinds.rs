//! The kinds of actor the desktop app can build: every app's.
//!
//! Each app is a dependency of this crate and lists its kinds, so a
//! configuration may name kinds from any app. Kinds that belong to no app,
//! `llm` among them, are here just once, with every app's tools.
//!
//! An app whose players have roles is a [`Game`]. The configurations that
//! name its kind are its own: it says which roles there are, and deals them.

use std::io::Write;

use anyhow::bail;
use free_agent::social::{RANDOM, Random};
use free_agent::{Actor, ActorSpec, Config, Deal, Episode, NoRoles, Players, Role, llm};
use free_agent_werewolf::WEREWOLF;

/// Some kinds of actor, and how to build one.
struct Kinds {
    kinds: &'static [&'static str],
    build: fn(&ActorSpec) -> anyhow::Result<Box<dyn Actor>>,
}

const KINDS: &[Kinds] = &[
    Kinds {
        kinds: &[llm::KIND],
        build: |spec| llm().build(spec),
    },
    Kinds {
        kinds: &[RANDOM],
        build: Random::build,
    },
    Kinds {
        kinds: free_agent_adder::KINDS,
        build: free_agent_adder::build,
    },
];

/// The `llm` kind with every app's tools.
fn llm() -> llm::Kind {
    free_agent_twenty_questions::add_tools(llm::Kind::new())
}

/// An app whose players have roles.
struct Game {
    /// The kind of actor that runs the game, which only this app has.
    kind: &'static str,
    /// Whether a configuration's players and their roles are right.
    check: fn(&Config) -> anyhow::Result<()>,
    /// An episode with the roles dealt.
    episode: fn(&Config, Box<dyn Write>) -> anyhow::Result<Episode>,
}

const GAMES: &[Game] = &[Game {
    kind: WEREWOLF,
    check: check_players::<free_agent_werewolf::Role>,
    episode: |config, log| {
        Episode::dealt(config, with_deal(WEREWOLF, free_agent_werewolf::build), log)
    },
}];

/// The game `config` is a configuration of, if it is one's.
fn game(config: &Config) -> Option<&'static Game> {
    GAMES
        .iter()
        .find(|game| config.actors.values().any(|actor| actor.kind == game.kind))
}

/// How a game's app builds an actor, once the roles are dealt.
type BuildDealt<R> = fn(&ActorSpec, &Deal<R>) -> anyhow::Result<Box<dyn Actor>>;

fn check_players<R: Role>(config: &Config) -> anyhow::Result<()> {
    Players::<R>::new(config).map(|_| ())
}

/// Builds actors of the kind `own` with `build`, which gets the deal, and
/// all others with [`build`].
fn with_deal<R: Role>(
    own: &'static str,
    build_own: BuildDealt<R>,
) -> impl Fn(&ActorSpec, &Deal<R>) -> anyhow::Result<Box<dyn Actor>> {
    move |spec, deal| {
        if spec.kind == own {
            build_own(spec, deal)
        } else {
            build(spec)
        }
    }
}

/// Builds the actor `spec` describes, whichever app its kind comes from.
fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
    match KINDS.iter().find(|some| some.kinds.contains(&spec.kind)) {
        Some(some) => (some.build)(spec),
        None => bail!("no kind of actor is called {:?}", spec.kind),
    }
}

/// Whether `config`'s players are right for the game it is of: that its
/// roles are that game's, and that their counts come to the number of
/// players.
pub fn check(config: &Config) -> anyhow::Result<()> {
    game(config).map_or(check_players::<NoRoles> as fn(&_) -> _, |game| game.check)(config)
}

/// An episode of `config` that writes its log to `log`. If it is of a game
/// with roles, they are dealt at random.
pub fn episode(config: &Config, log: impl Write + 'static) -> anyhow::Result<Episode> {
    match game(config) {
        Some(game) => (game.episode)(config, Box::new(log)),
        None => Episode::from_config(config, build, log),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use free_agent::Event;

    use super::*;

    const SEVEN: &str = include_str!("../../apps/werewolf/seven-players.yaml");

    #[test]
    fn no_two_apps_share_a_kind() {
        let mut seen = HashSet::new();
        let games = GAMES.iter().map(|game| &game.kind);
        for kind in KINDS.iter().flat_map(|some| some.kinds).chain(games) {
            assert!(seen.insert(kind), "two apps have a kind called {kind:?}");
        }
    }

    #[test]
    fn has_every_kind_the_apps_do() {
        for kind in [
            free_agent_adder::KINDS,
            free_agent_twenty_questions::KINDS,
            free_agent_werewolf::KINDS,
        ]
        .concat()
        {
            let ours = KINDS.iter().any(|some| some.kinds.contains(&kind));
            assert!(ours || GAMES.iter().any(|game| game.kind == kind), "{kind}");
        }
    }

    #[test]
    fn builds_every_kind_and_refuses_others() {
        // The model's endpoint needs no key, so building looks up nothing
        // in the keychain.
        let config = Config::from_yaml(
            "defaults: { model: { endpoint: { base_url: http://localhost:11434/v1 }, model: m } }\nactors: { a: { kind: any } }",
        )
        .unwrap();
        let build = |kind| {
            let mut spec = ActorSpec::new("a", &config).unwrap();
            spec.kind = kind;
            build(&spec)
        };
        for kind in KINDS.iter().flat_map(|some| some.kinds) {
            assert!(build(kind).is_ok(), "{kind}");
        }
        assert!(build("nope").is_err());
    }

    /// The configuration in the log of an episode of `config` that is
    /// stopped at once.
    fn logged(config: &Config) -> Config {
        let file = tempfile::NamedTempFile::new().unwrap();
        let episode = episode(config, file.reopen().unwrap()).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(episode.start(std::future::ready(())))
            .unwrap();
        let log = std::fs::read_to_string(file.path()).unwrap();
        match serde_json::from_str(log.lines().next().unwrap()).unwrap() {
            Event::Start { config, .. } => *config.unwrap(),
            other => panic!("the log starts with {other:?}"),
        }
    }

    #[test]
    fn the_log_has_the_settings_the_configuration_leaves_out() {
        const MODEL: &str =
            "model: { endpoint: { base_url: http://localhost:11434/v1 }, model: m }";
        let config = Config::from_yaml(&format!(
            "defaults: {{ {MODEL}, reconsider: false }}
players:
  count: 4
  kind: llm
  roles:
    werewolf: {{ count: 1, max_tokens: 9 }}
    villager:
actors: {{ environment: {{ kind: werewolf, thoughts: [start] }} }}"
        ))
        .unwrap();
        let log = logged(&config);
        assert_eq!(log.actors["environment"].settings["settle"], "20s");
        let roles = &log.players.as_ref().unwrap().roles;
        let block = |role: &str| roles[role].as_slice()[0].settings.clone();
        assert_eq!(block("villager")["max_tokens"], 1024);
        // What the configuration does give stays as and where it is.
        assert_eq!(block("werewolf")["max_tokens"], 9);
        assert!(!block("villager").contains_key("reconsider"));
        // Run again, there is nothing left to fill in.
        assert_eq!(logged(&log), log);

        let config = Config::from_yaml(&format!(
            "defaults: {{ {MODEL} }}\nactors: {{ host: {{ kind: llm, tools: [classify] }} }}"
        ))
        .unwrap();
        let host = &logged(&config).actors["host"].settings;
        assert_eq!(host["questions"], 20);
        assert!(host["time_limit"].is_string());
        assert_eq!(host["reconsider"], true);
        // Nothing is sent for it, so there is nothing to record.
        assert!(!host.contains_key("temperature"));
    }

    #[test]
    fn one_llm_kind_has_every_app_s_tools() {
        // No two tools have one name, or this would panic.
        let config = Config::from_yaml(
            "defaults: { model: { endpoint: { base_url: http://localhost:11434/v1 }, model: m } }
actors:
  a: { kind: llm, tools: [say, wait, think, speak, vote, classify] }",
        )
        .unwrap();
        assert!(episode(&config, std::io::sink()).is_ok());
    }

    #[test]
    fn a_werewolf_configuration_is_dealt_and_run_by_its_app() {
        // As in the example, but for a model that needs no key.
        let yaml = SEVEN.replace(", key_name: ANTHROPIC_API_KEY", "");
        let config = Config::from_yaml(&yaml).unwrap();
        check(&config).unwrap();
        episode(&config, std::io::sink()).unwrap();
    }

    #[test]
    fn a_role_the_game_lacks_is_refused_by_name() {
        let config = Config::from_yaml(&SEVEN.replace("    doctor:", "    merlin:")).unwrap();
        let error = format!("{:#}", check(&config).unwrap_err());
        assert!(error.contains("merlin"), "{error}");
        // And without a game, there are no roles.
        let config = Config::from_yaml(
            "players: { count: 2, kind: random, roles: { seer: {} } }\nactors: {}",
        )
        .unwrap();
        let error = format!("{:#}", check(&config).unwrap_err());
        assert!(error.contains("seer"), "{error}");
    }
}
