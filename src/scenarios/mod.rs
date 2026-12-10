//! The kinds of agent a configuration can name.

pub mod arithmetic;

use std::sync::Arc;

use anyhow::bail;

use crate::Agent;

pub fn build(kind: &str) -> anyhow::Result<Arc<dyn Agent>> {
    Ok(match kind {
        "asker" => Arc::new(arithmetic::Asker),
        "adder" => Arc::new(arithmetic::Adder),
        _ => bail!("no kind of agent is called {kind:?}"),
    })
}
