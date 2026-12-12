//! A run's configuration, in YAML.
//!
//! ```yaml
//! agents:
//!   asker:
//!     kind: asker
//!     thoughts:
//!       - { to: adder, numbers: [2, 3] }
//!   adder:
//!     kind: adder
//! ```

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Environment, scenarios};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub agents: BTreeMap<String, AgentConfig>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    /// Which kind of agent, from [`scenarios::build`].
    pub kind: String,
    /// Inception: the thoughts the agent finds on its queue at the start.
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

    /// An environment holding the configured agents, ready to start.
    pub fn environment(&self, log: impl Write + 'static) -> anyhow::Result<Environment> {
        let mut env = Environment::new(log);
        for (name, agent) in &self.agents {
            let built = scenarios::build(&agent.kind)
                .with_context(|| format!("building agent {name:?}"))?;
            env.add(name.clone(), built, agent.thoughts.clone())?;
        }
        Ok(env)
    }
}
