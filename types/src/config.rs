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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub actors: BTreeMap<String, ActorConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorConfig {
    /// Which kind of actor: a name the program running the actors knows,
    /// such as one of the `free-agent` library's scenarios.
    pub kind: String,
    /// Inception: the thoughts the actor finds on its queue at the start.
    #[serde(default)]
    pub thoughts: Vec<Value>,
}

impl Config {
    pub fn from_yaml(text: &str) -> anyhow::Result<Self> {
        Ok(serde_yaml_ng::from_str(text)?)
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_yaml(&text).with_context(|| format!("parsing {}", path.display()))
    }
}
