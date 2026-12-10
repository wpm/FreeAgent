use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;

use anyhow::{anyhow, bail};
use futures::StreamExt;
use futures::stream::SelectAll;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::{JoinHandle, JoinSet};
use tokio_stream::wrappers::UnboundedReceiverStream;
use uuid::Uuid;

use crate::agent::{Mailbox, Shared};
use crate::log::{self, Event, Logger};
use crate::{Agent, Context, Message};

struct Entry {
    name: String,
    agent: Arc<dyn Agent>,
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
    writer: std::thread::JoinHandle<std::io::Result<()>>,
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
        agent: impl Agent,
        inception: Vec<Value>,
    ) -> anyhow::Result<()> {
        self.add_shared(name.into(), Arc::new(agent), inception)
    }

    pub(crate) fn add_shared(
        &mut self,
        name: String,
        agent: Arc<dyn Agent>,
        inception: Vec<Value>,
    ) -> anyhow::Result<()> {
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

    /// Starts the run: each agent's inception thoughts go on its thought
    /// queue, and the loop begins handling messages.
    pub fn start(self) -> Running {
        let mut mailboxes = HashMap::new();
        let mut queues = SelectAll::new();
        let mut agents = Vec::new();
        for (i, e) in self.entries.into_iter().enumerate() {
            mailboxes.insert(e.name.clone(), e.mailbox);
            queues.push(
                UnboundedReceiverStream::new(e.received)
                    .map(move |m| (i, m))
                    .boxed(),
            );
            queues.push(
                UnboundedReceiverStream::new(e.thoughts)
                    .map(move |m| (i, m))
                    .boxed(),
            );
            agents.push((e.name, e.agent, e.inception));
        }
        let shared = Arc::new(Shared::new(mailboxes, self.logger.clone()));

        self.logger.event(Event::Start);
        let mut contexts = Vec::new();
        let mut handlers = Vec::new();
        for (name, agent, inception) in agents {
            let ctx = Arc::new(Context::new(&name, shared.clone()));
            for thought in inception {
                // Cannot fail: the name is one of ours and nothing has stopped.
                let _ = ctx.think(thought);
            }
            contexts.push(ctx);
            handlers.push(agent);
        }

        let task = tokio::spawn(run_loop(
            queues,
            contexts,
            handlers,
            shared.clone(),
            self.logger,
            self.writer,
        ));
        Running {
            stopper: Stopper { shared },
            task,
        }
    }
}

type Queues = SelectAll<futures::stream::BoxStream<'static, (usize, Message)>>;

/// The one loop: every agent's received and thought queues, treated alike.
async fn run_loop(
    mut queues: Queues,
    contexts: Vec<Arc<Context>>,
    handlers: Vec<Arc<dyn Agent>>,
    shared: Arc<Shared>,
    logger: Logger,
    writer: std::thread::JoinHandle<std::io::Result<()>>,
) -> anyhow::Result<()> {
    let mut tasks: JoinSet<(String, String, anyhow::Result<()>)> = JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = shared.stop.cancelled() => break Ok(()),
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                match done {
                    Ok((_, _, Ok(()))) => {}
                    Ok((agent, id, Err(e))) => {
                        let error = format!("{e:#}");
                        shared.while_running(|| {
                            logger.event(Event::Error { agent: agent.clone(), id: id.clone(), error })
                        });
                        shared.stop(None);
                        break Err(e.context(format!("{agent} failed handling {id}")));
                    }
                    Err(join) => {
                        shared.stop(None);
                        break Err(anyhow!("a handler panicked: {join}"));
                    }
                }
            }
            Some((i, message)) = queues.next() => {
                let ctx = contexts[i].clone();
                let agent = handlers[i].clone();
                let delivered = shared.while_running(|| {
                    logger.event(Event::Deliver { agent: ctx.name().to_owned(), id: message.id.clone() })
                });
                if delivered.is_none() {
                    break Ok(());
                }
                tasks.spawn(async move {
                    let id = message.id.clone();
                    let result = agent.handle(message, &ctx).await;
                    (ctx.name().to_owned(), id, result)
                });
            }
        }
    };
    // Stop acts now: cancel handlers still running, drop undelivered messages.
    tasks.shutdown().await;
    drop(queues);
    logger.close();
    let written = tokio::task::spawn_blocking(move || writer.join())
        .await?
        .map_err(|_| anyhow!("the log writer panicked"))?;
    written?;
    result
}

/// A started run.
pub struct Running {
    stopper: Stopper,
    task: JoinHandle<anyhow::Result<()>>,
}

impl Running {
    /// A handle that stops the run from outside, e.g. on Ctrl-C.
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    /// Waits until the run has stopped and its log is flushed.
    pub async fn wait(self) -> anyhow::Result<()> {
        self.task.await?
    }
}

/// Stops a run from outside it.
#[derive(Clone)]
pub struct Stopper {
    shared: Arc<Shared>,
}

impl Stopper {
    pub fn stop(&self) {
        self.shared.stop(None);
    }
}
