//! Adder, the first Free Agent app: an asker sends numbers to an adder, the
//! adder answers with their sum, and the asker stops the run.
//!
//! It runs from the command line (`adder`), or in the Free Agent desktop
//! app, which builds its actors with [`build`] too.

use anyhow::{Context as _, bail};
use async_trait::async_trait;
use free_agent::{Actor, ActorSpec, BuiltIn, Context, Message, to};
use serde::Deserialize;

/// The kinds of actor an Adder configuration can name.
pub const KINDS: &[&str] = &["asker", "adder"];

/// The configurations that come with the app.
pub const DEFAULTS: &[BuiltIn] = &[BuiltIn {
    id: "adder",
    yaml: include_str!("../adder.yaml"),
}];

/// Builds an actor of one of [`KINDS`]. Adder's kinds have no settings,
/// and ignore any they are given.
///
/// # Errors
///
/// When the kind is not one of [`KINDS`].
pub fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
    Ok(match spec.kind {
        "asker" => Box::new(Asker),
        "adder" => Box::new(Adder),
        kind => bail!("no kind of actor is called {kind:?}"),
    })
}

/// Acts on a thought `{to, numbers}` by sending `numbers` to `to`. Stops the
/// run on the first answer.
pub struct Asker;

#[derive(Deserialize)]
struct Ask {
    to: String,
    numbers: Vec<i64>,
}

#[async_trait(?Send)]
impl Actor for Asker {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if message.is_thought() {
            let Ask { to, numbers } = serde_json::from_value(message.payload)?;
            ctx.send(free_agent::to(&to), numbers)
        } else {
            ctx.log(serde_json::json!({ "answer": message.payload, "from": message.from }));
            ctx.stop();
            Ok(())
        }
    }
}

/// Answers a list of whole numbers, such as `[2, 3]`, with their sum, `5`.
pub struct Adder;

#[async_trait(?Send)]
impl Actor for Adder {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let numbers: Vec<i64> =
            serde_json::from_value(message.payload).context("expected a list of whole numbers")?;
        ctx.send(to(&message.from), sum(&numbers)?)
    }
}

fn sum(numbers: &[i64]) -> anyhow::Result<i64> {
    numbers
        .iter()
        .try_fold(0i64, |total, &n| total.checked_add(n))
        .context("the sum overflows")
}

#[cfg(test)]
mod tests {
    use super::sum;

    #[test]
    fn sums() {
        assert_eq!(sum(&[2, 3]).unwrap(), 5);
        assert_eq!(sum(&[1, 2, -4]).unwrap(), -1);
        assert_eq!(sum(&[]).unwrap(), 0);
        assert!(sum(&[i64::MAX, 1]).is_err());
    }
}
