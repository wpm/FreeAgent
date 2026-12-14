//! A run's configuration, in YAML.
//!
//! ```yaml
//! actors:
//!   asker:
//!     kind: asker
//!     thoughts:
//!       - { to: adder, numbers: [2, 3] }
//!   adder:
//!     kind: adder
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A run's configuration: its actors, by name. Unknown fields are an
/// error, so a misspelled one is caught rather than ignored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Every actor in the run, by the name others send to it by.
    pub actors: BTreeMap<String, ActorConfig>,
}

/// One actor's configuration: what kind it is and what it starts with.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorConfig {
    /// Which kind of actor: a name the program running the actors knows,
    /// such as the Adder app's `asker` and `adder`.
    pub kind: String,
    /// Inception: the thoughts the actor finds on its queue at the start.
    #[serde(default)]
    pub thoughts: Vec<Value>,
}

impl Config {
    /// The configuration written in `text`, as YAML.
    ///
    /// # Errors
    ///
    /// When `text` is not YAML or not a configuration, such as one with
    /// an unknown field.
    pub fn from_yaml(text: &str) -> anyhow::Result<Self> {
        Ok(serde_yaml_ng::from_str(text)?)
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
        Self::from_yaml(&text).with_context(|| format!("parsing {}", path.display()))
    }
}
