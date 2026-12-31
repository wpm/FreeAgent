//! A player with no model, for games without one.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};

use anyhow::Context as _;
use async_trait::async_trait;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use serde::Deserialize;
use serde_json::Value;

use super::{Act, Change, Told};
use crate::{Actor, ActorSpec, Context, Message, to};

/// The name of the kind.
pub const RANDOM: &str = "random";

/// A player that says nothing, and answers each ballot at once with a
/// choice at random among its options.
///
/// Its one setting, `seed`, makes it choose the same way every time. Players
/// that share a seed still choose apart from each other, as each one's name
/// counts too.
pub struct Random {
    /// Its state: where it is in its row of random numbers.
    rng: RefCell<StdRng>,
}

#[derive(Deserialize)]
struct Settings {
    #[serde(default)]
    seed: Option<u64>,
}

impl Random {
    /// Builds the player `spec` describes.
    ///
    /// # Errors
    ///
    /// When `seed` is not a whole number, zero or more.
    pub fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
        let settings: Settings = serde_json::from_value(Value::Object(spec.settings.clone()))
            .with_context(|| format!("{:?}'s settings", spec.name))?;
        let rng = match settings.seed {
            Some(seed) => {
                let mut hasher = DefaultHasher::new();
                (seed, spec.name).hash(&mut hasher);
                StdRng::seed_from_u64(hasher.finish())
            }
            None => StdRng::from_rng(&mut rand::rng()),
        };
        Ok(Box::new(Random {
            rng: RefCell::new(rng),
        }))
    }
}

#[async_trait(?Send)]
impl Actor for Random {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let told = Told::read(&message.payload).unwrap_or_default();
        for change in told.changes {
            if let Change::MayVote {
                ballot,
                options,
                choose,
                ..
            } = change
            {
                let choice = options
                    .sample(&mut *self.rng.borrow_mut(), choose)
                    .cloned()
                    .collect();
                ctx.send(
                    to(&message.from),
                    Act::Vote {
                        ballot,
                        choice: Some(choice),
                    },
                )?;
            }
        }
        Ok(())
    }
}
