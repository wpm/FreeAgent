//! The kinds of actor the desktop app can build: every app's.
//!
//! Each app is a dependency of this crate and lists its kinds, so a
//! configuration may name kinds from any app.

use anyhow::bail;
use free_agent::Actor;

/// An app's kinds of actor, and how to build one.
struct App {
    kinds: &'static [&'static str],
    build: fn(&str) -> anyhow::Result<Box<dyn Actor>>,
}

const APPS: &[App] = &[App {
    kinds: free_agent_adder::KINDS,
    build: free_agent_adder::build,
}];

/// Builds an actor of `kind`, whichever app it comes from.
pub fn build(kind: &str) -> anyhow::Result<Box<dyn Actor>> {
    match APPS.iter().find(|app| app.kinds.contains(&kind)) {
        Some(app) => (app.build)(kind),
        None => bail!("no kind of actor is called {kind:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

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
        for kind in APPS.iter().flat_map(|app| app.kinds) {
            assert!(build(kind).is_ok(), "{kind}");
        }
        assert!(build("nope").is_err());
    }
}
