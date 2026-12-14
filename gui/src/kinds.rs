//! The kinds of actor the desktop app can build: every app's.
//!
//! Each app is a dependency of this crate and lists its kinds, so a
//! configuration may name kinds from any app.

use anyhow::bail;
use free_agent::{Actor, ActorSpec};
use model_discovery::ModelSpec;

/// Builds an actor, given the app's default model for actors whose
/// settings and defaults name none.
type Build = fn(&ActorSpec, Option<&ModelSpec>) -> anyhow::Result<Box<dyn Actor>>;

/// An app's kinds of actor, and how to build one.
struct App {
    kinds: &'static [&'static str],
    build: Build,
}

const APPS: &[App] = &[
    App {
        kinds: free_agent_adder::KINDS,
        build: |spec, _| free_agent_adder::build(spec),
    },
    App {
        kinds: free_agent_twenty_questions::KINDS,
        build: |spec, model| {
            free_agent_twenty_questions::kind()
                .default_model(model.cloned())
                .build(spec)
        },
    },
];

/// Builds the actor `spec` describes, whichever app its kind comes from.
/// An actor that calls a model and names none, in its settings or in the
/// configuration's defaults, uses `default_model`.
pub fn build(
    spec: &ActorSpec,
    default_model: Option<&ModelSpec>,
) -> anyhow::Result<Box<dyn Actor>> {
    match APPS.iter().find(|app| app.kinds.contains(&spec.kind)) {
        Some(app) => (app.build)(spec, default_model),
        None => bail!("no kind of actor is called {:?}", spec.kind),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use model_discovery::Endpoint;

    use super::*;

    #[test]
    fn no_two_apps_share_a_kind() {
        let mut seen = HashSet::new();
        for kind in APPS.iter().flat_map(|app| app.kinds) {
            assert!(seen.insert(kind), "two apps have a kind called {kind:?}");
        }
    }

    fn spec<'a>(kind: &'a str, config: &'a free_agent::Config) -> ActorSpec<'a> {
        ActorSpec {
            name: "a",
            kind,
            settings: Default::default(),
            config,
        }
    }

    /// A model on an endpoint that needs no key, so building looks up
    /// nothing in the keychain.
    fn local() -> ModelSpec {
        ModelSpec {
            endpoint: Endpoint::new("http://localhost:11434/v1", None),
            model: "m".into(),
        }
    }

    #[test]
    fn builds_every_kind_and_refuses_others() {
        let config = free_agent::Config::default();
        for kind in APPS.iter().flat_map(|app| app.kinds) {
            assert!(
                build(&spec(kind, &config), Some(&local())).is_ok(),
                "{kind}"
            );
        }
        assert!(build(&spec("nope", &config), Some(&local())).is_err());
    }

    #[test]
    fn the_default_model_is_the_last_resort() {
        let config = free_agent::Config::default();
        let llm = spec(free_agent::llm::KIND, &config);
        assert!(build(&llm, None).is_err());
        assert!(build(&llm, Some(&local())).is_ok());
    }
}
