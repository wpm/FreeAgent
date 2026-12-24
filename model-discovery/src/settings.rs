//! What the user chose, kept between runs by a [`Storage`](crate::Storage).

use serde::{Deserialize, Serialize};

use crate::{ModelSpec, Registry};

/// The user's endpoints and the models they chose before. Only the
/// user's part of the [`Registry`] is saved; the built-in set comes from
/// the source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The endpoints to choose from: the built-in set with the user's
    /// changes.
    #[serde(default)]
    pub endpoints: Registry,
    /// The models chosen before.
    #[serde(default)]
    pub recent: Recent,
}

/// The models chosen before, most recent first, each once.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recent(Vec<ModelSpec>);

impl Recent {
    /// How many selections are remembered.
    pub const LIMIT: usize = 10;

    /// Remember that `spec` was chosen: it comes first, and the oldest
    /// beyond [`Recent::LIMIT`] is forgotten.
    pub fn remember(&mut self, spec: ModelSpec) {
        self.0.retain(|seen| *seen != spec);
        self.0.insert(0, spec);
        self.0.truncate(Self::LIMIT);
    }

    /// The last model chosen, if any: a picker's starting point.
    pub fn last(&self) -> Option<&ModelSpec> {
        self.0.first()
    }

    /// Every remembered model, most recent first.
    pub fn iter(&self) -> impl Iterator<Item = &ModelSpec> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Endpoint;

    fn spec(model: &str) -> ModelSpec {
        ModelSpec {
            endpoint: Endpoint::new("https://api.example.com/v1", None),
            model: model.to_string(),
        }
    }

    #[test]
    fn the_most_recent_choice_comes_first_and_each_comes_once() {
        let mut recent = Recent::default();
        assert_eq!(recent.last(), None);
        recent.remember(spec("a"));
        recent.remember(spec("b"));
        recent.remember(spec("a"));
        let models: Vec<_> = recent.iter().map(|s| s.model.as_str()).collect();
        assert_eq!(models, ["a", "b"]);
        assert_eq!(recent.last(), Some(&spec("a")));
    }

    #[test]
    fn only_the_latest_choices_are_remembered() {
        let mut recent = Recent::default();
        for n in 0..Recent::LIMIT + 3 {
            recent.remember(spec(&n.to_string()));
        }
        assert_eq!(recent.iter().count(), Recent::LIMIT);
        assert_eq!(recent.iter().last().unwrap().model, "3");
    }
}
