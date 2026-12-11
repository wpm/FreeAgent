//! The kinds of agent a configuration can name.

pub mod arithmetic;

use anyhow::bail;

use crate::Agent;

pub fn build(kind: &str) -> anyhow::Result<Box<dyn Agent>> {
    Ok(match kind {
        "asker" => Box::new(arithmetic::Asker),
        "adder" => Box::new(arithmetic::Adder),
        _ => bail!("no kind of agent is called {kind:?}"),
    })
}
