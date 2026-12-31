# free-agent

Self-directed actors that talk by sending asynchronous messages.

An **episode** is one run of many **actors**, which share nothing and know each other only by name. There are no turns: an actor handles each message as it arrives, and acts on its own initiative by sending messages to itself, which are its thoughts. Everything sent and delivered goes to a JSONL log, so a run can be read back, replayed or trained on.

```toml
[dependencies]
free-agent = "0.3"
```

## Example

A greeter starts with a thought, says it to an echo, and stops the run at the answer.

```rust
use async_trait::async_trait;
use free_agent::{Actor, Context, Episode, Message, to};
use serde_json::json;

struct Echo;

#[async_trait(?Send)]
impl Actor for Echo {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.send(to(&message.from), message.payload)
    }
}

struct Greeter;

#[async_trait(?Send)]
impl Actor for Greeter {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if message.is_thought() {
            ctx.send(to("echo"), message.payload)
        } else {
            ctx.stop();
            Ok(())
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let mut episode = Episode::new(std::io::stdout());
    episode.add("echo", Box::new(Echo), vec![])?;
    episode.add("greeter", Box::new(Greeter), vec![json!("hello")])?;
    episode.start(std::future::pending()).await
}
```

## What is in it

- **Actors and episodes.** One loop on one thread runs every actor, with many handler calls in flight at once.
- **The `llm` actor.** An actor that is a prompt, and acts through tools its model calls. It works with any OpenAI-compatible endpoint; [`model-discovery`](https://crates.io/crates/model-discovery) finds the models.
- **Configurations.** A run's actors, prompts and settings can come from a YAML file.
- **Players and roles.** A game can say how many players it has and deal their roles at random.
- **Social games.** The discussions and votes that games such as Werewolf are made of.

The [Free Agent repository](https://github.com/wpm/FreeAgent) has a desktop app and games built on this crate. The API is still changing: until 1.0, a minor version may break it.

## License

MIT or Apache-2.0, at your option.
