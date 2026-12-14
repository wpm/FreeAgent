//! Runs the Adder configuration end to end.

use std::future::pending;
use std::io::Write;
use std::sync::{Arc, Mutex};

use free_agent::{Config, Environment};
use free_agent_adder::build;
use serde_json::{Value, json};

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

#[tokio::test]
async fn asks_answers_and_stops() {
    let config = Config::from_yaml(include_str!("../adder.yaml")).unwrap();
    let log = Buffer::default();
    Environment::from_config(&config, build, log.clone())
        .unwrap()
        .start(pending())
        .await
        .unwrap();

    let lines = log.lines();
    let events: Vec<&str> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
    assert_eq!(
        events,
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
    assert_eq!(sends[1]["to"], json!(["adder"]));
    assert_eq!(sends[2]["payload"], 5);
    assert_eq!(sends[2]["to"], json!(["asker"]));
    assert_eq!(lines.last().unwrap()["by"], "asker");
    let run = &lines[0]["run"];
    assert!(lines.iter().all(|l| &l["run"] == run));
}

#[test]
fn unknown_kinds_are_refused() {
    let config = Config::from_yaml("actors: { a: { kind: nope } }").unwrap();
    assert!(Environment::from_config(&config, build, Buffer::default()).is_err());
}
