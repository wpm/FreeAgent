//! The kinds of actor a configuration can name.

pub mod arithmetic;

use anyhow::bail;

use crate::Actor;

pub fn build(kind: &str) -> anyhow::Result<Box<dyn Actor>> {
    Ok(match kind {
        "asker" => Box::new(arithmetic::Asker),
        "adder" => Box::new(arithmetic::Adder),
        _ => bail!("no kind of actor is called {kind:?}"),
    })
}
