use std::cell::RefCell;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use free_agent::config::Config;
use free_agent::{Agent, Context, Environment, Message};
use serde_json::{Value, json};
use tokio::sync::{Barrier, oneshot};

/// A log destination the test can read back.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Buffer {
    fn lines(&self) -> Vec<Value> {
        let bytes = self.0.lock().unwrap();
        std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn events(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|l| l["event"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn arithmetic_asks_answers_and_stops() {
    let config = Config::from_yaml(include_str!("../examples/arithmetic.yaml")).unwrap();
    let log = Buffer::default();
    config
        .environment(log.clone())
        .unwrap()
        .start()
        .await
        .unwrap();

    let lines = log.lines();
    assert_eq!(
        events(&lines),
        [
            "start", "send", "deliver", "send", "deliver", "send", "deliver", "log", "stop"
        ]
    );
    let sends: Vec<&Value> = lines
        .iter()
        .filter(|l| l["event"] == "send")
        .map(|l| &l["message"])
        .collect();
    assert_eq!(sends[1]["payload"], json!([2, 3]));
    assert_eq!(sends[1]["to"], "adder");
    assert_eq!(sends[2]["payload"], 5);
    assert_eq!(sends[2]["to"], "asker");
    assert_eq!(lines.last().unwrap()["by"], "asker");
    let run = &lines[0]["run"];
    assert!(lines.iter().all(|l| &l["run"] == run));
}

/// Waits for a second message before handling either, so it only finishes
/// if the environment runs two of its handlers at once. If it ran them one
/// at a time, the first would wait forever.
struct Pair(Barrier);

#[async_trait(?Send)]
impl Agent for Pair {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        if self.0.wait().await.is_leader() {
            ctx.stop();
        }
        Ok(())
    }
}

// With the clock paused, the timeout cannot race the handlers: time moves
// only once every task is stuck, so it fires if and only if they deadlock.
#[tokio::test(start_paused = true)]
async fn one_agent_handles_several_messages_at_once() {
    let mut env = Environment::new(Buffer::default());
    env.add(
        "pair",
        Box::new(Pair(Barrier::new(2))),
        vec![json!(1), json!(2)],
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), env.start())
        .await
        .expect("handlers ran one at a time")
        .unwrap();
}

/// Counts in thoughts forever, never stopping on its own. Says when it has
/// reached ten, so the test can stop it at a known point.
struct Ruminator {
    reached_ten: RefCell<Option<oneshot::Sender<()>>>,
}

#[async_trait(?Send)]
impl Agent for Ruminator {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let n = message.payload.as_u64().unwrap();
        if n == 10 {
            let tell = self.reached_ten.borrow_mut().take().unwrap();
            tell.send(()).unwrap();
        }
        ctx.think(n + 1)
    }
}

#[tokio::test]
async fn stop_from_outside_ends_the_run_cleanly() {
    let log = Buffer::default();
    let mut env = Environment::new(log.clone());
    let (tell, reached_ten) = oneshot::channel();
    let ruminator = Ruminator {
        reached_ten: RefCell::new(Some(tell)),
    };
    env.add("ruminator", Box::new(ruminator), vec![json!(0)])
        .unwrap();
    let stopper = env.stopper();
    let (result, ()) = tokio::join!(env.start(), async {
        reached_ten.await.unwrap();
        stopper.stop();
    });
    result.unwrap();

    let lines = log.lines();
    let thoughts: Vec<u64> = lines
        .iter()
        .filter(|l| l["event"] == "send")
        .map(|l| l["message"]["payload"].as_u64().unwrap())
        .collect();
    assert!(thoughts.starts_with(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]));
    let stops: Vec<&Value> = lines.iter().filter(|l| l["event"] == "stop").collect();
    assert_eq!(stops.len(), 1);
    assert!(stops[0].get("by").is_none());
    // Nothing is logged after the stop, though the ruminator may still have
    // been running when it came.
    assert_eq!(lines.last().unwrap()["event"], "stop");
}

struct Faulty;

#[async_trait(?Send)]
impl Agent for Faulty {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.send("nobody", "hello")
    }
}

#[tokio::test]
async fn a_failing_handler_stops_the_run_with_its_error() {
    let log = Buffer::default();
    let mut env = Environment::new(log.clone());
    env.add("faulty", Box::new(Faulty), vec![json!(null)])
        .unwrap();
    let error = env.start().await.unwrap_err();
    assert!(format!("{error:#}").contains("unknown agent \"nobody\""));
    assert_eq!(
        events(&log.lines()),
        ["start", "send", "deliver", "error", "stop"]
    );
}

#[test]
fn unknown_kinds_and_fields_are_refused() {
    let bad_kind = Config::from_yaml("agents: { a: { kind: nope } }").unwrap();
    assert!(bad_kind.environment(Buffer::default()).is_err());
    assert!(Config::from_yaml("agents: { a: { kind: adder, colour: red } }").is_err());
}

/// A log destination that refuses every write.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("disk full"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_log_that_cannot_be_written_fails_the_run() {
    let config = Config::from_yaml(include_str!("../examples/arithmetic.yaml")).unwrap();
    let error = config
        .environment(Broken)
        .unwrap()
        .start()
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("disk full"));
}
