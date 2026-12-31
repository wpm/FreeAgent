//! The [`Episode`]: one run of many actors, from start to stop.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;

use anyhow::{Context as _, bail};
use futures::StreamExt;
use futures::stream::{FuturesUnordered, SelectAll};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_util::sync::CancellationToken;
use tokio_util::time::DelayQueue;
use uuid::Uuid;

use crate::actor::{Mailbox, RunServices, Timer};
use crate::log::Logger;
use crate::{
    Actor, ActorSettings, Config, Context, Deal, Dealt, Event, Message, NoRoles, Players, Role,
};

/// What a program's builder is given to make one actor of a
/// configuration (see [`Episode::from_config`]).
#[derive(Debug)]
pub struct ActorSpec<'a> {
    /// The actor's name.
    pub name: &'a str,
    /// Its kind, which decides what the builder makes.
    pub kind: &'a str,
    /// Its own settings merged over the configuration's defaults (see
    /// [`Config::settings`]). A kind gets them as its own type with
    /// [`read`](Self::read).
    pub settings: ActorSettings,
    /// The whole configuration: its named prompts, and the other actors,
    /// with any `players:` already made actors of (see
    /// [`Config::with_deal`]).
    pub config: &'a Config,
    /// What the settings lack and [`read`](Self::read) filled in.
    filled_in: RefCell<ActorSettings>,
}

impl<'a> ActorSpec<'a> {
    /// The spec of the actor called `name` in `config`, or `None` if it has
    /// no such actor.
    pub fn new(name: &'a str, config: &'a Config) -> Option<Self> {
        Some(ActorSpec {
            name,
            kind: &config.actors.get(name)?.kind,
            settings: config.settings(name)?,
            config,
            filled_in: RefCell::default(),
        })
    }

    /// The actor's settings as `T`, the type of its kind or of one of its
    /// tools. Whatever `T` fills in for a setting the configuration leaves
    /// out goes in the log's copy of the configuration, so that the log has
    /// every setting the run used. One that `T` leaves at nothing (`None`)
    /// stays out.
    ///
    /// # Errors
    ///
    /// When the settings do not fit `T`. The error names the actor.
    pub fn read<T: Serialize + DeserializeOwned>(&self) -> anyhow::Result<T> {
        let read = || -> serde_json::Result<T> {
            let settings: T = serde_json::from_value(Value::Object(self.settings.clone()))?;
            if let Value::Object(all) = serde_json::to_value(&settings)? {
                let missing = all
                    .into_iter()
                    .filter(|(key, value)| !value.is_null() && !self.settings.contains_key(key));
                self.filled_in.borrow_mut().extend(missing);
            }
            Ok(settings)
        };
        read().with_context(|| format!("{:?}'s settings", self.name))
    }
}

struct Entry {
    name: String,
    actor: Box<dyn Actor>,
    inception: Vec<Value>,
    mailbox: Mailbox,
    queue: UnboundedReceiver<Message>,
}

/// Holds the actors of one run. Add every actor, then [`start`](Self::start).
pub struct Episode {
    run: Uuid,
    /// What the actors were built from, for the log's `start` event.
    config: Option<Config>,
    /// What its players were dealt, for the same event.
    deal: Vec<Dealt>,
    entries: Vec<Entry>,
    logger: Logger,
}

impl Episode {
    /// A new episode that writes its JSONL log to `log`.
    pub fn new(log: impl Write + 'static) -> Self {
        let run = Uuid::new_v4();
        let logger = Logger::new(run, Box::new(log));
        Episode {
            run,
            config: None,
            deal: Vec::new(),
            entries: Vec::new(),
            logger,
        }
    }

    /// An episode holding the actors `config` describes, ready to
    /// start. `build` makes each actor from its [`ActorSpec`]: the kind its
    /// configuration names, and its settings merged with the defaults. The
    /// kinds are the program's own, such as an app's. The log's `start` event
    /// carries `config`, with the settings it leaves out filled in (see
    /// [`ActorSpec::read`]).
    ///
    /// Any `players:` are all alike. A game with roles uses
    /// [`dealt`](Self::dealt).
    ///
    /// # Errors
    ///
    /// When `build` fails for an actor (the error names it), or the
    /// configuration's `players:` have roles or are wrong in some other way
    /// (see [`Players::new`]).
    pub fn from_config(
        config: &Config,
        build: impl Fn(&ActorSpec) -> anyhow::Result<Box<dyn Actor>>,
        log: impl Write + 'static,
    ) -> anyhow::Result<Self> {
        Self::dealt::<NoRoles>(config, |spec, _| build(spec), log)
    }

    /// As [`from_config`](Self::from_config), for a game whose players have
    /// roles, which are dealt to them at random. `build` is handed the deal
    /// too, for the actor that runs the game. The log's `start` event carries
    /// `config`, with its `players:` as they were written but for the
    /// settings they leave out, and the deal.
    ///
    /// # Errors
    ///
    /// When `build` fails for an actor (the error names it), or the
    /// configuration's `players:` are wrong, such as a role that is not one
    /// of `R`'s (see [`Players::new`]).
    pub fn dealt<R: Role>(
        config: &Config,
        build: impl Fn(&ActorSpec, &Deal<R>) -> anyhow::Result<Box<dyn Actor>>,
        log: impl Write + 'static,
    ) -> anyhow::Result<Self> {
        let deal = Players::new(config)?.deal(&mut rand::rng());
        Self::from_deal(config, &deal, build, log)
    }

    /// As [`dealt`](Self::dealt), with a deal already made.
    ///
    /// # Errors
    ///
    /// When `build` fails for an actor (the error names it), or `deal` is
    /// not of `config`'s players.
    pub fn from_deal<R: Role>(
        config: &Config,
        deal: &Deal<R>,
        build: impl Fn(&ActorSpec, &Deal<R>) -> anyhow::Result<Box<dyn Actor>>,
        log: impl Write + 'static,
    ) -> anyhow::Result<Self> {
        let count = config.players.as_ref().map_or(0, |players| players.count);
        if deal.players().len() != count {
            bail!(
                "{} players were dealt, but the configuration has {count}",
                deal.players().len()
            );
        }
        let mut episode = Episode::new(log);
        episode.deal = deal.logged();
        let mut complete = config.clone();
        let config = &config.with_deal(&episode.deal)?;
        for (name, actor) in &config.actors {
            // Always there: the name is from the same configuration.
            let Some(spec) = ActorSpec::new(name, config) else {
                continue;
            };
            let built = build(&spec, deal).with_context(|| format!("building actor {name:?}"))?;
            if let Some(settings) = complete.settings_mut(name, &episode.deal) {
                settings.extend(spec.filled_in.into_inner());
            }
            episode.add(name.clone(), built, actor.thoughts.clone())?;
        }
        episode.config = Some(complete);
        Ok(episode)
    }

    /// Calls `observer` with every event of the run as it happens, the
    /// same events the log records. A front end uses it to show the
    /// messages. It runs on the run's one thread, inside the loop, so it
    /// should be quick.
    pub fn observe(&mut self, observer: impl Fn(&Event) + 'static) {
        self.logger.observe(Box::new(observer));
    }

    /// This run's id, stamped on every log line.
    pub fn run_id(&self) -> Uuid {
        self.run
    }

    /// Adds an actor. `inception` is the thoughts it will find on its queue
    /// when the run starts.
    ///
    /// # Errors
    ///
    /// When an actor already has this name.
    pub fn add(
        &mut self,
        name: impl Into<String>,
        actor: Box<dyn Actor>,
        inception: Vec<Value>,
    ) -> anyhow::Result<()> {
        let name = name.into();
        if self.entries.iter().any(|e| e.name == name) {
            bail!("two actors are named {name:?}");
        }
        let (mailbox, queue) = unbounded_channel();
        self.entries.push(Entry {
            name,
            actor,
            inception,
            mailbox,
            queue,
        });
        Ok(())
    }

    /// Starts the run, and returns once it has stopped and its log is
    /// flushed. The run stops when an actor calls stop, when a handler
    /// fails, or when `stop_when` completes: pass e.g. a Ctrl-C signal, or
    /// [`std::future::pending`] for no stop from outside. Each actor's
    /// inception thoughts go on its queue, then one loop takes from every actor's queue, received messages and
    /// thoughts alike, with many handler calls in flight at once. The same
    /// loop keeps the run's timers (see [`Context::think_after`]) and puts
    /// each on its actor's queue when it is due.
    ///
    /// Everything runs in this one future, on one thread: the handler calls
    /// are concurrent, not parallel. That is the simplest design, and it
    /// needs no `Arc` or locks; revisit it if actors start blocking each
    /// other.
    ///
    /// # Errors
    ///
    /// The first handler error, which stops the run, or the first error
    /// writing the log.
    pub async fn start(self, stop_when: impl Future<Output = ()>) -> anyhow::Result<()> {
        let mut stop_when = std::pin::pin!(stop_when);
        let mut actors: Vec<(String, Box<dyn Actor>)> = Vec::new();
        let mut queues = SelectAll::new();
        let mut mailboxes = BTreeMap::new();
        let mut inceptions = Vec::new();
        for (i, e) in self.entries.into_iter().enumerate() {
            mailboxes.insert(e.name.clone(), e.mailbox);
            queues.push(UnboundedReceiverStream::new(e.queue).map(move |m| (i, m)));
            actors.push((e.name, e.actor));
            inceptions.push(e.inception);
        }
        let (timers_tx, mut new_timers) = unbounded_channel::<Timer>();
        let mut timers = DelayQueue::new();
        let run = RunServices {
            mailboxes,
            logger: self.logger,
            timers: timers_tx,
            stopped: CancellationToken::new(),
        };
        let contexts: Vec<Context> = actors
            .iter()
            .enumerate()
            .map(|(i, (name, _))| Context::new(i, name, &run))
            .collect();

        run.logger.event(Event::Start {
            config: self.config.map(Box::new),
            deal: self.deal,
        });
        for (ctx, inception) in contexts.iter().zip(inceptions) {
            for thought in inception {
                // Cannot fail: the name is the actor's own.
                let _ = ctx.think(thought);
            }
        }

        let mut in_flight = FuturesUnordered::new();
        let result = loop {
            tokio::select! {
                biased;
                _ = run.stopped.cancelled() => break Ok(()),
                () = &mut stop_when => {
                    run.stop(None);
                    break Ok(());
                }
                Some((i, id, result)) = in_flight.next(), if !in_flight.is_empty() => {
                    let (i, id, result): (usize, String, anyhow::Result<()>) = (i, id, result);
                    if let Err(e) = result {
                        if run.is_stopped() {
                            break Ok(());
                        }
                        let actor = &actors[i].0;
                        let error = format!("{e:#}");
                        run.logger.event(Event::Error { actor: actor.clone(), id: id.clone(), error });
                        run.stop(None);
                        break Err(e.context(format!("{actor} failed handling {id}")));
                    }
                }
                // A new timer is filed at once, so one set while the
                // loop is busy is still due when it was meant to be.
                Some(timer) = new_timers.recv() => {
                    timers.insert_at((timer.actor, timer.payload), timer.due);
                }
                // A due timer becomes an ordinary thought on its actor's
                // queue, sent and logged like any other.
                Some(expired) = timers.next(), if !timers.is_empty() => {
                    let (i, payload) = expired.into_inner();
                    // Cannot fail: the name is the actor's own.
                    let _ = contexts[i].think(payload);
                }
                Some((i, message)) = queues.next() => {
                    // A handler polled just now may have stopped the run.
                    if run.is_stopped() {
                        break Ok(());
                    }
                    let (name, actor) = &actors[i];
                    let ctx = &contexts[i];
                    let id = message.id.clone();
                    run.logger.event(Event::Deliver { actor: name.clone(), id: id.clone() });
                    in_flight.push(async move { (i, id, actor.handle(message, ctx).await) });
                }
            }
        };
        // Stop acts now: cancel handlers still running, drop undelivered
        // messages and timers not yet due, then flush the log.
        drop(in_flight);
        drop(timers);
        drop(queues);
        drop(contexts);
        run.logger.finish()?;
        result
    }
}
