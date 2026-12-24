//! The endpoints to choose from: the built-in set, with the user's own
//! changes on top.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::Endpoint;

/// The built-in endpoints, by name, from `builtin.yaml` in this module's
/// source.
pub fn builtin() -> &'static BTreeMap<String, Endpoint> {
    static BUILTIN: LazyLock<BTreeMap<String, Endpoint>> = LazyLock::new(|| {
        serde_yaml_ng::from_str(include_str!("builtin.yaml"))
            .expect("builtin.yaml is a map of endpoints (a test checks it)")
    });
    &BUILTIN
}

/// The endpoints to choose from, by name.
///
/// What a user does is kept apart from the built-in set, as an overlay:
/// the endpoints they added or changed, and the names of the built-in ones
/// they removed. Only the overlay is saved, so after an upgrade:
///
/// - a new built-in endpoint appears;
/// - a built-in endpoint the release changes (a new URL, say) changes,
///   unless the user changed it themselves, when theirs stays;
/// - a built-in endpoint the user removed stays removed;
/// - a built-in endpoint the release drops goes, unless the user changed
///   it, when theirs stays as their own.
///
/// A name, not a URL, identifies an endpoint, so a built-in one can move
/// to a new URL and still be the one the user removed or changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Overlay", into = "Overlay")]
pub struct Registry {
    builtin: BTreeMap<String, Endpoint>,
    overlay: Overlay,
}

/// What the user did to the built-in set: what a [`Registry`] saves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Overlay {
    /// Endpoints the user added, or built-in ones they changed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    added: BTreeMap<String, Endpoint>,
    /// Built-in endpoints the user removed.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    removed: BTreeSet<String>,
}

impl From<Overlay> for Registry {
    fn from(overlay: Overlay) -> Self {
        Self::with_builtin(builtin().clone(), overlay)
    }
}

impl From<Registry> for Overlay {
    fn from(registry: Registry) -> Self {
        registry.overlay
    }
}

impl Default for Registry {
    fn default() -> Self {
        Overlay::default().into()
    }
}

/// Where an endpoint in a [`Registry`] comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The built-in set, as this release has it.
    BuiltIn,
    /// The user: a built-in endpoint they changed.
    Changed,
    /// The user: one they added.
    Added,
}

/// An endpoint in a [`Registry`].
#[derive(Debug, Clone, PartialEq)]
pub struct Entry<'a> {
    /// The name it is known by, such as `anthropic`.
    pub name: &'a str,
    /// The endpoint.
    pub endpoint: &'a Endpoint,
    /// Whether it is built in, changed by the user or added by the user.
    pub origin: Origin,
}

impl Registry {
    /// The user's `overlay` on `builtin`, in place of this release's set.
    fn with_builtin(builtin: BTreeMap<String, Endpoint>, overlay: Overlay) -> Self {
        Self { builtin, overlay }
    }

    /// The endpoint named `name`, if there is one.
    pub fn get(&self, name: &str) -> Option<&Endpoint> {
        match self.overlay.added.get(name) {
            Some(endpoint) => Some(endpoint),
            None if self.overlay.removed.contains(name) => None,
            None => self.builtin.get(name),
        }
    }

    /// The endpoint named `name`, with where it comes from.
    pub fn entry<'a>(&'a self, name: &'a str) -> Option<Entry<'a>> {
        if let Some(endpoint) = self.overlay.added.get(name) {
            let origin = if self.builtin.contains_key(name) {
                Origin::Changed
            } else {
                Origin::Added
            };
            return Some(Entry {
                name,
                endpoint,
                origin,
            });
        }
        if self.overlay.removed.contains(name) {
            return None;
        }
        self.builtin.get(name).map(|endpoint| Entry {
            name,
            endpoint,
            origin: Origin::BuiltIn,
        })
    }

    /// Every endpoint, by name.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        let names: BTreeSet<&str> = self
            .builtin
            .keys()
            .chain(self.overlay.added.keys())
            .map(String::as_str)
            .collect();
        names.into_iter().filter_map(|name| self.entry(name))
    }

    /// `endpoint` with the headers its registered counterpart has and it
    /// lacks. An endpoint written by hand, in a configuration say, often
    /// gives only a URL and a key name; this adds what the registry knows
    /// its requests need, such as Anthropic's `anthropic-version`.
    ///
    /// The counterpart has the same base URL, with or without a final
    /// `/`. If several do, one with the same key name is preferred.
    /// Headers `endpoint` sets itself stay as they are, and an endpoint
    /// with no counterpart comes back unchanged.
    #[must_use]
    pub fn complete(&self, endpoint: &Endpoint) -> Endpoint {
        let mut complete = endpoint.normalized();
        let counterpart = self
            .entries()
            .map(|entry| entry.endpoint)
            .filter(|known| known.normalized().base_url == complete.base_url)
            .min_by_key(|known| known.key_name != complete.key_name);
        let Some(known) = counterpart else {
            return endpoint.clone();
        };
        for (name, value) in &known.headers {
            let set = |own: &String| own.eq_ignore_ascii_case(name);
            if !complete.headers.keys().any(set) {
                complete.headers.insert(name.clone(), value.clone());
            }
        }
        complete
    }

    /// Name `endpoint` `name`, replacing any endpoint of that name. A
    /// built-in name changes the built-in endpoint, and brings it back if
    /// it was removed. Setting a built-in endpoint to what it is already
    /// leaves it built-in, so a later release can still change it.
    pub fn add(&mut self, name: impl Into<String>, endpoint: Endpoint) {
        let name = name.into();
        self.overlay.removed.remove(&name);
        if self.builtin.get(&name) == Some(&endpoint) {
            self.overlay.added.remove(&name);
        } else {
            self.overlay.added.insert(name, endpoint);
        }
    }

    /// Remove the endpoint named `name`. Returns whether there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        let was = self.get(name).is_some();
        self.overlay.added.remove(name);
        if self.builtin.contains_key(name) {
            self.overlay.removed.insert(name.to_string());
        }
        was
    }

    /// Undo whatever the user did to the built-in endpoint `name`: it is
    /// back as the release has it. Returns whether `name` is built in.
    pub fn reset(&mut self, name: &str) -> bool {
        if !self.builtin.contains_key(name) {
            return false;
        }
        self.overlay.added.remove(name);
        self.overlay.removed.remove(name);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::name;

    fn endpoint(url: &str) -> Endpoint {
        Endpoint::new(url, None)
    }

    /// A built-in set of two endpoints.
    fn release(a: &str, b: &str) -> BTreeMap<String, Endpoint> {
        BTreeMap::from([("a".into(), endpoint(a)), ("b".into(), endpoint(b))])
    }

    fn names(registry: &Registry) -> Vec<(&str, &str, Origin)> {
        registry
            .entries()
            .map(|e| (e.name, e.endpoint.base_url.as_str(), e.origin))
            .collect()
    }

    #[test]
    fn the_builtin_set_parses_and_names_keys_but_never_holds_them() {
        let anthropic = &builtin()["anthropic"];
        assert_eq!(anthropic.base_url, "https://api.anthropic.com/v1");
        assert_eq!(anthropic.key_name, Some(name("ANTHROPIC_API_KEY")));
        assert_eq!(builtin()["ollama"].key_name, None);
        assert_eq!(Registry::default().entries().count(), builtin().len());
    }

    #[test]
    fn an_endpoint_written_by_hand_gets_the_headers_the_registry_knows() {
        let registry = Registry::default();
        let anthropic = registry.get("anthropic").unwrap();
        let key = Some(name("ANTHROPIC_API_KEY"));
        for url in [
            "https://api.anthropic.com/v1",
            "https://api.anthropic.com/v1/",
        ] {
            let bare = Endpoint::new(url, key.clone());
            assert_eq!(&registry.complete(&bare), anthropic);
        }

        // Its own headers win, whatever their case.
        let own = Endpoint::new("https://api.anthropic.com/v1", key)
            .with_header("Anthropic-Version", "2099-01-01");
        assert_eq!(registry.complete(&own), own);

        // A URL the registry does not have is left alone.
        let unknown = endpoint("https://api.example.com/v1/");
        assert_eq!(registry.complete(&unknown), unknown);
    }

    #[test]
    fn a_counterpart_with_the_same_key_is_preferred() {
        let keyed = |key: &str| Endpoint::new("https://api.example.com/v1", Some(name(key)));
        let mut registry = Registry::default();
        registry.add("home", keyed("HOME_KEY").with_header("org", "home"));
        registry.add("work", keyed("WORK_KEY").with_header("org", "work"));
        let org = |key| registry.complete(&keyed(key)).headers["org"].clone();
        assert_eq!(org("HOME_KEY"), "home");
        assert_eq!(org("WORK_KEY"), "work");

        // Another key at a known URL still gets what the URL needs.
        let other = Endpoint::new("https://api.anthropic.com/v1", Some(name("OTHER_KEY")));
        let complete = registry.complete(&other);
        assert_eq!(complete.key_name, other.key_name);
        assert_eq!(complete.headers["anthropic-version"], "2023-06-01");
    }

    #[test]
    fn a_user_adds_changes_removes_and_resets_endpoints() {
        let mut registry = Registry::with_builtin(release("A1", "B1"), Overlay::default());
        registry.add("c", endpoint("C"));
        registry.add("a", endpoint("A-mine"));
        assert!(registry.remove("b"));
        assert!(!registry.remove("b"));
        assert_eq!(
            names(&registry),
            [("a", "A-mine", Origin::Changed), ("c", "C", Origin::Added)]
        );
        assert!(registry.reset("a"));
        assert!(registry.reset("b"));
        assert!(!registry.reset("c"));
        assert!(registry.remove("c"));
        assert_eq!(
            names(&registry),
            [("a", "A1", Origin::BuiltIn), ("b", "B1", Origin::BuiltIn)]
        );
        assert_eq!(registry.overlay, Overlay::default());
    }

    #[test]
    fn adding_a_builtin_endpoint_as_it_is_keeps_it_builtin() {
        let mut registry = Registry::with_builtin(release("A1", "B1"), Overlay::default());
        registry.remove("a");
        registry.add("a", endpoint("A1"));
        assert_eq!(registry.entry("a").unwrap().origin, Origin::BuiltIn);
        assert_eq!(registry.overlay, Overlay::default());
    }

    #[test]
    fn an_upgrade_reaches_every_endpoint_the_user_has_not_touched() {
        let mut old = Registry::with_builtin(release("A1", "B1"), Overlay::default());
        old.add("a", endpoint("A-mine"));
        old.remove("b");
        old.add("mine", endpoint("M"));
        let saved = serde_yaml_ng::to_string(&old).unwrap();

        // The next release moves `a` and `b`, and adds `c`.
        let mut next = release("A2", "B2");
        next.insert("c".into(), endpoint("C2"));
        let overlay: Overlay = serde_yaml_ng::from_str(&saved).unwrap();
        let new = Registry::with_builtin(next, overlay.clone());
        assert_eq!(
            names(&new),
            [
                ("a", "A-mine", Origin::Changed),
                ("c", "C2", Origin::BuiltIn),
                ("mine", "M", Origin::Added),
            ]
        );

        // A release that drops `a` leaves the user's version as theirs.
        let dropped = BTreeMap::from([("b".into(), endpoint("B3"))]);
        let new = Registry::with_builtin(dropped, overlay);
        assert_eq!(
            names(&new),
            [("a", "A-mine", Origin::Added), ("mine", "M", Origin::Added)]
        );
    }

    #[test]
    fn only_the_overlay_is_saved() {
        let mut registry = Registry::default();
        assert_eq!(serde_yaml_ng::to_string(&registry).unwrap(), "{}\n");
        registry.remove("openai");
        registry.add("local", endpoint("http://localhost:8080/v1"));
        let yaml = serde_yaml_ng::to_string(&registry).unwrap();
        assert_eq!(
            yaml,
            "added:\n  local:\n    base_url: http://localhost:8080/v1\nremoved:\n- openai\n"
        );
        let back: Registry = serde_yaml_ng::from_str(&yaml).unwrap();
        assert_eq!(back, registry);
    }
}
