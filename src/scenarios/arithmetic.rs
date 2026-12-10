//! The first scenario: an asker sends a sum to an adder, the adder answers,
//! and the asker stops the run.

use anyhow::Context as _;
use async_trait::async_trait;
use serde::Deserialize;

use crate::{Agent, Context, Message};

/// Acts on a thought `{to, ask}` by sending `ask` to `to`. Stops the run on
/// the first answer.
pub struct Asker;

#[derive(Deserialize)]
struct Ask {
    to: String,
    ask: String,
}

#[async_trait]
impl Agent for Asker {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if message.is_thought() {
            let Ask { to, ask } = serde_json::from_value(message.payload)?;
            ctx.send(&to, ask)
        } else {
            ctx.log(serde_json::json!({ "answer": message.payload, "from": message.from }));
            ctx.stop();
            Ok(())
        }
    }
}

/// Answers a sum such as `"2+3"` with its value as a string, `"5"`.
pub struct Adder;

#[async_trait]
impl Agent for Adder {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let text = message
            .payload
            .as_str()
            .context("expected a sum as a string")?;
        let sum = add(text)?;
        ctx.send(&message.from, sum.to_string())
    }
}

fn add(text: &str) -> anyhow::Result<i64> {
    text.split('+')
        .map(|term| {
            let term = term.trim();
            term.parse::<i64>()
                .with_context(|| format!("{term:?} is not a whole number"))
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::add;

    #[test]
    fn adds() {
        assert_eq!(add("2+3").unwrap(), 5);
        assert_eq!(add(" 1 + 2 + -4 ").unwrap(), -1);
        assert!(add("2+x").is_err());
    }
}
