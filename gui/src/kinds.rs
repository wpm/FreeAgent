//! The kinds of actor the desktop app can build: every app's.
//!
//! Each app is a dependency of this crate and lists its kinds, so a
//! configuration may name kinds from any app.

use anyhow::bail;
use free_agent::{Actor, ActorSpec};

/// An app's kinds of actor, and how to build one.
struct App {
    kinds: &'static [&'static str],
    build: fn(&ActorSpec) -> anyhow::Result<Box<dyn Actor>>,
}

const APPS: &[App] = &[
    App {
        kinds: free_agent_adder::KINDS,
        build: free_agent_adder::build,
    },
    App {
        kinds: free_agent_twenty_questions::KINDS,
        build: free_agent_twenty_questions::build,
    },
];

/// Builds the actor `spec` describes, whichever app its kind comes from.
pub fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
    match APPS.iter().find(|app| app.kinds.contains(&spec.kind)) {
        Some(app) => (app.build)(spec),
        None => bail!("no kind of actor is called {:?}", spec.kind),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use free_agent::Config;

    use super::*;

    #[test]
    fn no_two_apps_share_a_kind() {
        let mut seen = HashSet::new();
        for kind in APPS.iter().flat_map(|app| app.kinds) {
            assert!(seen.insert(kind), "two apps have a kind called {kind:?}");
        }
    }

    #[test]
    fn builds_every_kind_and_refuses_others() {
        // The model's endpoint needs no key, so building looks up nothing
        // in the keychain.
        let config = Config::from_yaml(
            "defaults: { model: { endpoint: { base_url: http://localhost:11434/v1 }, model: m } }\nactors: {}",
        )
        .unwrap();
        let build = |kind| {
            build(&ActorSpec {
                name: "a",
                kind,
                settings: config.defaults.clone(),
                config: &config,
            })
        };
        for kind in APPS.iter().flat_map(|app| app.kinds) {
            assert!(build(kind).is_ok(), "{kind}");
        }
        assert!(build("nope").is_err());
    }
}
