use std::collections::HashMap;
use std::io::{self, Write};

use anyhow::{anyhow, bail};
use futures::StreamExt;
use futures::stream::{FuturesUnordered, SelectAll};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::agent::{Mailbox, RunServices};
use crate::log::{self, Event, Logger};
use crate::{Agent, Context, Message};

struct Entry {
    name: String,
    agent: Box<dyn Agent>,
    inception: Vec<Value>,
    mailbox: Mailbox,
    received: UnboundedReceiver<Message>,
    thoughts: UnboundedReceiver<Message>,
}

/// Holds the agents of one run. Add every agent, then [`start`](Self::start).
pub struct Environment {
    run: Uuid,
    entries: Vec<Entry>,
    logger: Logger,
    writer: std::thread::JoinHandle<io::Result<()>>,
    outside: CancellationToken,
}

impl Environment {
    /// A new environment that writes its JSONL log to `log`.
    pub fn new(log: impl Write + Send + 'static) -> Self {
        let run = Uuid::new_v4();
        let (logger, writer) = log::spawn(run, Box::new(log));
        Environment {
            run,
            entries: Vec::new(),
            logger,
            writer,
            outside: CancellationToken::new(),
        }
    }

    /// This run's id, stamped on every log line.
    pub fn run_id(&self) -> Uuid {
        self.run
    }

    /// Adds an agent. `inception` is what it will find on its thought queue
    /// when the run starts.
    pub fn add(
        &mut self,
        name: impl Into<String>,
        agent: Box<dyn Agent>,
        inception: Vec<Value>,
    ) -> anyhow::Result<()> {
        let name = name.into();
        if self.entries.iter().any(|e| e.name == name) {
            bail!("two agents are named {name:?}");
        }
        let (received_tx, received) = unbounded_channel();
        let (thoughts_tx, thoughts) = unbounded_channel();
        self.entries.push(Entry {
            name,
            agent,
            inception,
            mailbox: Mailbox {
                received: received_tx,
                thoughts: thoughts_tx,
            },
            received,
            thoughts,
        });
        Ok(())
    }

    /// A handle that stops the run from outside it, e.g. on Ctrl-C.
    pub fn stopper(&self) -> Stopper {
        Stopper(self.outside.clone())
    }

    /// Starts the run, and returns once it has stopped and its log is
    /// flushed. Each agent's inception thoughts go on its thought queue,
    /// then one loop handles every agent's received and thought queues
    /// alike, with many handler calls in flight at once.
    ///
    /// Everything runs in this one future, on one thread: the handler calls
    /// are concurrent, not parallel. That is the simplest design, and it
    /// needs no `Arc` or locks; revisit it if agents start blocking each
    /// other.
    pub async fn start(self) -> anyhow::Result<()> {
        let mut agents: Vec<(String, Box<dyn Agent>)> = Vec::new();
        let mut queues = SelectAll::new();
        let mut mailboxes = HashMap::new();
        let mut inceptions = Vec::new();
        for (i, e) in self.entries.into_iter().enumerate() {
            mailboxes.insert(e.name.clone(), e.mailbox);
            for queue in [e.received, e.thoughts] {
                queues.push(UnboundedReceiverStream::new(queue).map(move |m| (i, m)));
            }
            agents.push((e.name, e.agent));
            inceptions.push(e.inception);
        }
        let run = RunServices {
            mailboxes,
            logger: self.logger.clone(),
            stopped: CancellationToken::new(),
        };
        let contexts: Vec<Context> = agents
            .iter()
            .map(|(name, _)| Context::new(name, run.clone()))
            .collect();

        self.logger.event(Event::Start);
        for (ctx, inception) in contexts.iter().zip(inceptions) {
            for thought in inception {
                // Cannot fail: the name is the agent's own.
                let _ = ctx.think(thought);
            }
        }

        let mut in_flight = FuturesUnordered::new();
        let result = loop {
            tokio::select! {
                biased;
                _ = run.stopped.cancelled() => break Ok(()),
                _ = self.outside.cancelled() => {
                    run.stop(None);
                    break Ok(());
                }
                Some((i, id, result)) = in_flight.next(), if !in_flight.is_empty() => {
                    let (i, id, result): (usize, String, anyhow::Result<()>) = (i, id, result);
                    if let Err(e) = result {
                        if run.is_stopped() {
                            break Ok(());
                        }
                        let agent = &agents[i].0;
                        let error = format!("{e:#}");
                        self.logger.event(Event::Error { agent: agent.clone(), id: id.clone(), error });
                        run.stop(None);
                        break Err(e.context(format!("{agent} failed handling {id}")));
                    }
                }
                Some((i, message)) = queues.next() => {
                    // A handler polled just now may have stopped the run.
                    if run.is_stopped() {
                        break Ok(());
                    }
                    let (name, agent) = &agents[i];
                    let ctx = &contexts[i];
                    let id = message.id.clone();
                    self.logger.event(Event::Deliver { agent: name.clone(), id: id.clone() });
                    in_flight.push(async move { (i, id, agent.handle(message, ctx).await) });
                }
            }
        };
        // Stop acts now: cancel handlers still running, drop undelivered
        // messages, then flush the log.
        drop(in_flight);
        drop(queues);
        self.logger.close();
        // Waiting on the writer thread through `spawn_blocking` also tells a
        // paused test clock that work is still going on.
        let writer = self.writer;
        tokio::task::spawn_blocking(move || writer.join())
            .await?
            .map_err(|_| anyhow!("the log writer panicked"))??;
        result
    }
}

/// Stops a run from outside it.
#[derive(Clone)]
pub struct Stopper(CancellationToken);

impl Stopper {
    pub fn stop(&self) {
        self.0.cancel();
    }
}
