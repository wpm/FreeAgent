use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use free_agent::config::Config;
use free_agent::{Agent, Context, Environment, Message};
use serde_json::{Value, json};
use tokio::sync::Barrier;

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
        .wait()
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
    assert_eq!(sends[1]["payload"], "2+3");
    assert_eq!(sends[1]["to"], "adder");
    assert_eq!(sends[2]["payload"], "5");
    assert_eq!(sends[2]["to"], "asker");
    assert_eq!(lines.last().unwrap()["by"], "asker");
    let run = &lines[0]["run"];
    assert!(lines.iter().all(|l| &l["run"] == run));
}

/// Waits for a second message before handling either, so it only finishes
/// if the environment runs two of its handlers at once.
struct Pair(Barrier);

#[async_trait]
impl Agent for Pair {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        if self.0.wait().await.is_leader() {
            ctx.stop();
        }
        Ok(())
    }
}

#[tokio::test]
async fn one_agent_handles_several_messages_at_once() {
    let mut env = Environment::new(Buffer::default());
    env.add("pair", Pair(Barrier::new(2)), vec![json!(1), json!(2)])
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), env.start().wait())
        .await
        .expect("handlers ran one at a time")
        .unwrap();
}

/// Thinks forever, never stopping on its own.
struct Ruminator;

#[async_trait]
impl Agent for Ruminator {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        tokio::task::yield_now().await;
        ctx.think(message.payload.as_u64().unwrap() + 1)
    }
}

#[tokio::test]
async fn stop_from_outside_ends_the_run_cleanly() {
    let log = Buffer::default();
    let mut env = Environment::new(log.clone());
    env.add("ruminator", Ruminator, vec![json!(0)]).unwrap();
    let running = env.start();
    let stopper = running.stopper();
    tokio::time::sleep(Duration::from_millis(20)).await;
    stopper.stop();
    running.wait().await.unwrap();

    let lines = log.lines();
    assert!(lines.len() > 3);
    let stops: Vec<&Value> = lines.iter().filter(|l| l["event"] == "stop").collect();
    assert_eq!(stops.len(), 1);
    assert!(stops[0].get("by").is_none());
    // Nothing is logged after the stop.
    assert_eq!(lines.last().unwrap()["event"], "stop");
}

struct Faulty;

#[async_trait]
impl Agent for Faulty {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.send("nobody", "hello")
    }
}

#[tokio::test]
async fn a_failing_handler_stops_the_run_with_its_error() {
    let log = Buffer::default();
    let mut env = Environment::new(log.clone());
    env.add("faulty", Faulty, vec![json!(null)]).unwrap();
    let error = env.start().wait().await.unwrap_err();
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
