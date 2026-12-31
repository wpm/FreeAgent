//! One game-free exchange with a real model. Opt-in: it needs
//! `ANTHROPIC_API_KEY` (in the keychain or the environment) and costs a
//! request.
//!
//! ```sh
//! cargo test -p free-agent --test live_llm -- --ignored
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use free_agent::{Actor, ActorSpec, Config, Context, Episode, Message, llm};

/// Hears one message, keeps it, and stops the run.
struct Ear(Rc<RefCell<Option<Message>>>);

#[async_trait(?Send)]
impl Actor for Ear {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        *self.0.borrow_mut() = Some(message);
        ctx.stop();
        Ok(())
    }
}

#[tokio::test]
#[ignore = "talks to Anthropic; needs ANTHROPIC_API_KEY"]
async fn a_real_model_says_hello_through_its_tool() {
    let config = Config::from_yaml(
        "
prompts:
  greeter: When you are told to start, greet the others by saying hello.
actors:
  greeter:
    kind: llm
    prompt: [greeter]
    tools: [say, wait]
    model:
      endpoint: { base_url: https://api.anthropic.com/v1, key_name: ANTHROPIC_API_KEY }
      model: claude-haiku-5-5
    thoughts: [start]
  ear: { kind: ear }
",
    )
    .unwrap();
    let heard = Rc::new(RefCell::new(None));
    let kind = llm::Kind::new();
    let episode = Episode::from_config(
        &config,
        |spec: &ActorSpec| -> anyhow::Result<Box<dyn Actor>> {
            match spec.kind {
                "ear" => Ok(Box::new(Ear(heard.clone()))),
                _ => kind.build(spec),
            }
        },
        std::io::stderr(),
    )
    .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        episode.start(std::future::pending()),
    )
    .await
    .expect("no greeting within two minutes")
    .unwrap();
    let heard = heard.borrow();
    let message = heard.as_ref().unwrap();
    assert_eq!(message.from, "greeter");
    let text = message.payload.as_str().unwrap().to_lowercase();
    assert!(text.contains("hello") || text.contains("hi"), "{text}");
}
