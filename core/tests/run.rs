//! Runs of the episode with small actors: delivery, thoughts, timers,
//! stopping and the log.

use std::cell::RefCell;
use std::future::pending;
use std::io::Write;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use free_agent::{
    Actor, ActorSpec, Config, Context, Deal, Episode, Event, LoggedRun, Message, Players,
};
use serde::{Deserialize, Serialize};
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

/// Waits for a second message before handling either, so it only finishes
/// if the episode runs two of its handlers at once. If it ran them one
/// at a time, the first would wait forever.
struct Pair(Barrier);

#[async_trait(?Send)]
impl Actor for Pair {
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
async fn one_actor_handles_several_messages_at_once() {
    let mut episode = Episode::new(Buffer::default());
    episode
        .add(
            "pair",
            Box::new(Pair(Barrier::new(2))),
            vec![json!(1), json!(2)],
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), episode.start(pending()))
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
impl Actor for Ruminator {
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
    let mut episode = Episode::new(log.clone());
    let (tell, reached_ten) = oneshot::channel();
    let ruminator = Ruminator {
        reached_ten: RefCell::new(Some(tell)),
    };
    episode
        .add("ruminator", Box::new(ruminator), vec![json!(0)])
        .unwrap();
    episode
        .start(async { reached_ten.await.unwrap() })
        .await
        .unwrap();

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
impl Actor for Faulty {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.send(free_agent::to("nobody"), "hello")
    }
}

#[tokio::test]
async fn a_failing_handler_stops_the_run_with_its_error() {
    let log = Buffer::default();
    let mut episode = Episode::new(log.clone());
    episode
        .add("faulty", Box::new(Faulty), vec![json!(null)])
        .unwrap();
    let error = episode.start(pending()).await.unwrap_err();
    assert!(format!("{error:#}").contains("unknown actor \"nobody\""));
    assert_eq!(
        events(&log.lines()),
        ["start", "send", "deliver", "error", "stop"]
    );
}

/// Builds the kinds of actor these tests configure in YAML: `impatient`,
/// and `told`, which logs the settings it was built with.
fn build(spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
    match spec.kind {
        "impatient" => Ok(Box::new(Impatient)),
        "told" => Ok(Box::new(Told(spec.settings.clone()))),
        kind => anyhow::bail!("no kind of actor is called {kind:?}"),
    }
}

/// Logs the settings it was built with, then stops the run.
struct Told(free_agent::ActorSettings);

#[async_trait(?Send)]
impl Actor for Told {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.log(&self.0);
        ctx.stop();
        Ok(())
    }
}

#[tokio::test]
async fn builders_get_settings_merged_with_the_defaults() {
    let config = Config::from_yaml(
        "defaults: { temperature: 0.8, model: m }\nactors: { a: { kind: told, thoughts: [go], temperature: 0.2 } }",
    )
    .unwrap();
    let log = Buffer::default();
    Episode::from_config(&config, build, log.clone())
        .unwrap()
        .start(pending())
        .await
        .unwrap();
    let lines = log.lines();
    let logged = lines.iter().find(|l| l["event"] == "log").unwrap();
    assert_eq!(logged["data"], json!({ "temperature": 0.2, "model": "m" }));
}

#[tokio::test]
async fn a_configuration_builds_its_actors_with_their_thoughts() {
    let config = Config::from_yaml("actors: { a: { kind: impatient, thoughts: [go] } }").unwrap();
    let log = Buffer::default();
    Episode::from_config(&config, build, log.clone())
        .unwrap()
        .start(pending())
        .await
        .unwrap();
    let lines = log.lines();
    assert_eq!(
        events(&lines),
        ["start", "send", "deliver", "timer", "stop"]
    );
    assert_eq!(lines[1]["message"]["payload"], "go");
    assert_eq!(lines.last().unwrap()["by"], "a");
}

#[test]
fn unknown_kinds_are_refused_and_name_the_actor() {
    let bad_kind = Config::from_yaml("actors: { a: { kind: nope } }").unwrap();
    let Err(error) = Episode::from_config(&bad_kind, build, Buffer::default()) else {
        panic!("built an unknown kind");
    };
    let error = format!("{error:#}");
    assert!(
        error.contains("\"a\"") && error.contains("\"nope\""),
        "{error}"
    );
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
    let config = Config::from_yaml("actors: { a: { kind: impatient, thoughts: [go] } }").unwrap();
    let error = Episode::from_config(&config, build, Broken)
        .unwrap()
        .start(pending())
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("disk full"));
}

/// Sets timers on its first thought and records when each thought arrives,
/// in seconds since the run began. Stops on the last timer.
struct Sleeper {
    began: tokio::time::Instant,
    seen: Rc<RefCell<Vec<(String, u64)>>>,
}

#[async_trait(?Send)]
impl Actor for Sleeper {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let what = message.payload.as_str().unwrap().to_owned();
        let at = self.began.elapsed().as_secs();
        self.seen.borrow_mut().push((what.clone(), at));
        match what.as_str() {
            "go" => {
                ctx.think_after(Duration::from_secs(30), "late")?;
                ctx.think_after(Duration::from_secs(10), "early")?;
                ctx.think("now")?;
            }
            "late" => ctx.stop(),
            _ => {}
        }
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn timers_become_thoughts_when_due() {
    let log = Buffer::default();
    let mut episode = Episode::new(log.clone());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sleeper = Sleeper {
        began: tokio::time::Instant::now(),
        seen: seen.clone(),
    };
    episode
        .add("sleeper", Box::new(sleeper), vec![json!("go")])
        .unwrap();
    episode.start(pending()).await.unwrap();

    let seen = seen.borrow();
    let seen: Vec<(&str, u64)> = seen.iter().map(|(w, t)| (w.as_str(), *t)).collect();
    assert_eq!(seen, [("go", 0), ("now", 0), ("early", 10), ("late", 30)]);

    let lines = log.lines();
    let timers: Vec<(&Value, &Value)> = lines
        .iter()
        .filter(|l| l["event"] == "timer")
        .map(|l| (&l["payload"], &l["delay_ms"]))
        .collect();
    assert_eq!(
        timers,
        [
            (&json!("late"), &json!(30_000)),
            (&json!("early"), &json!(10_000))
        ]
    );
    // A due timer is sent and delivered like any other thought.
    let late = lines
        .iter()
        .find(|l| l["event"] == "send" && l["message"]["payload"] == "late")
        .unwrap();
    assert_eq!(late["message"]["from"], "sleeper");
    assert_eq!(late["message"]["to"], json!(["sleeper"]));
}

/// Sets an hour's timer and stops at once.
struct Impatient;

#[async_trait(?Send)]
impl Actor for Impatient {
    async fn handle(&self, _: Message, ctx: &Context) -> anyhow::Result<()> {
        ctx.think_after(Duration::from_secs(3600), "never")?;
        ctx.stop();
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn stop_drops_timers_not_yet_due() {
    let log = Buffer::default();
    let mut episode = Episode::new(log.clone());
    episode
        .add("impatient", Box::new(Impatient), vec![json!("go")])
        .unwrap();
    let began = tokio::time::Instant::now();
    episode.start(pending()).await.unwrap();

    assert!(began.elapsed() < Duration::from_secs(3600));
    assert_eq!(
        events(&log.lines()),
        ["start", "send", "deliver", "timer", "stop"]
    );
}

/// Remembers every message it receives. On its first thought it sends that
/// thought's payload `{to, say}` to `to` (a list of names, or `null` for a
/// broadcast), then stops the run on a timer, once the others have had
/// time to receive it.
struct Speaker {
    heard: Rc<RefCell<Vec<(String, Message)>>>,
}

#[async_trait(?Send)]
impl Actor for Speaker {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if message.is_thought() {
            if message.payload == "done" {
                ctx.stop();
                return Ok(());
            }
            let to = serde_json::from_value(message.payload["to"].clone())?;
            ctx.send(to, message.payload["say"].clone())?;
            ctx.think_after(Duration::from_secs(1), "done")?;
        } else {
            self.heard
                .borrow_mut()
                .push((ctx.name().to_owned(), message));
        }
        Ok(())
    }
}

/// Runs a speaker, `a`, with listeners `b`, `c` and `d`; `a`'s one thought is
/// `{to, say: "hi"}`. Returns who heard what, and the log.
async fn speak(to: Value) -> (anyhow::Result<()>, Vec<(String, Message)>, Vec<Value>) {
    let log = Buffer::default();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let mut episode = Episode::new(log.clone());
    for name in ["a", "b", "c", "d"] {
        let thoughts = if name == "a" {
            vec![json!({ "to": to, "say": "hi" })]
        } else {
            vec![]
        };
        let speaker = Speaker {
            heard: heard.clone(),
        };
        episode.add(name, Box::new(speaker), thoughts).unwrap();
    }
    let result = episode.start(pending()).await;
    let heard = heard.borrow().clone();
    (result, heard, log.lines())
}

fn hearers(heard: &[(String, Message)]) -> Vec<&str> {
    let mut names: Vec<&str> = heard.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    names
}

#[tokio::test(start_paused = true)]
async fn a_broadcast_reaches_everyone_but_the_sender() {
    let (result, heard, lines) = speak(json!(null)).await;
    result.unwrap();
    assert_eq!(hearers(&heard), ["b", "c", "d"]);
    // One message, one id, for every recipient.
    assert!(heard.iter().all(|(_, m)| m.id == "a/2" && m.to.is_none()));

    let send = lines
        .iter()
        .find(|l| l["event"] == "send" && l["message"]["payload"] == "hi")
        .unwrap();
    assert_eq!(send["message"]["to"], json!(null));
    assert_eq!(send["recipients"], json!(["b", "c", "d"]));
    let delivered: Vec<&Value> = lines
        .iter()
        .filter(|l| l["event"] == "deliver" && l["id"] == "a/2")
        .map(|l| &l["actor"])
        .collect();
    assert_eq!(delivered, [&json!("b"), &json!("c"), &json!("d")]);
}

#[tokio::test(start_paused = true)]
async fn a_set_reaches_exactly_its_members() {
    let (result, heard, lines) = speak(json!(["d", "b"])).await;
    result.unwrap();
    assert_eq!(hearers(&heard), ["b", "d"]);
    let send = lines
        .iter()
        .find(|l| l["event"] == "send" && l["message"]["payload"] == "hi")
        .unwrap();
    assert_eq!(send["message"]["to"], json!(["b", "d"]));
    assert_eq!(send["recipients"], json!(["b", "d"]));
}

#[tokio::test(start_paused = true)]
async fn bad_recipients_are_errors() {
    for (to, error) in [
        (json!([]), "empty set"),
        (json!(["b", "nobody"]), "unknown actor \"nobody\""),
        (json!(["a", "b"]), "itself together with other actors"),
    ] {
        let (result, heard, _) = speak(to.clone()).await;
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains(error), "{to}: {message}");
        assert!(heard.is_empty(), "{to}");
    }
}

#[tokio::test]
async fn a_run_reads_back_from_its_log() {
    let config = Config::from_yaml(
        "defaults: { model: m }\nprompts: { rules: Play fair. }\nactors: { b: { kind: impatient, thoughts: [go] }, a: { kind: told, temperature: 0.2 } }",
    )
    .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    Episode::from_config(&config, build, file.reopen().unwrap())
        .unwrap()
        .start(pending())
        .await
        .unwrap();
    let run = LoggedRun::load(file.path()).unwrap();
    // As text, so the order counts too.
    assert_eq!(
        serde_json::to_string(&run.config).unwrap(),
        serde_json::to_string(&config).unwrap()
    );
    assert!(matches!(run.events.last(), Some(Event::Stop { by: Some(by) }) if by == "b"));
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Talker,
    Listener,
}

#[tokio::test]
async fn a_run_of_dealt_players_reads_back_with_its_deal() {
    let config = Config::from_yaml(
        "players:
  count: 3
  kind: told
  roles:
    talker: { count: 1, kind: impatient, thoughts: [go] }
    listener:
actors: { b: { kind: told } }",
    )
    .unwrap();
    let deal = Players::new(&config)
        .unwrap()
        .give(&[Role::Listener, Role::Talker, Role::Listener])
        .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    let built = RefCell::new(Vec::new());
    let make = |spec: &ActorSpec, deal: &Deal<Role>| {
        built.borrow_mut().push((
            spec.name.to_owned(),
            deal.role(spec.name).map(|r| r == Role::Talker),
            spec.config.actors.len(),
        ));
        build(spec)
    };
    Episode::from_deal(&config, &deal, make, file.reopen().unwrap())
        .unwrap()
        .start(pending())
        .await
        .unwrap();
    assert_eq!(
        *built.borrow(),
        [
            ("b".into(), None, 4),
            ("Alice".into(), Some(false), 4),
            ("Bob".into(), Some(true), 4),
            ("Carol".into(), Some(false), 4),
        ]
    );
    let run = LoggedRun::load(file.path()).unwrap();
    assert_eq!(
        serde_json::to_string(&run.config).unwrap(),
        serde_json::to_string(&config).unwrap()
    );
    assert_eq!(run.deal, deal.logged());
    assert!(matches!(run.events.last(), Some(Event::Stop { by: Some(by) }) if by == "Bob"));

    let other = Config::from_yaml("actors: { b: { kind: told } }").unwrap();
    assert!(Episode::from_deal(&other, &deal, make, std::io::sink()).is_err());
}

/// Counts what reached it, up to its last flush.
#[derive(Clone, Default)]
struct Flushed {
    written: Rc<RefCell<usize>>,
    flushed: Rc<RefCell<usize>>,
}

impl Write for Flushed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        *self.written.borrow_mut() += bytes.iter().filter(|&&b| b == b'\n').count();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        *self.flushed.borrow_mut() = *self.written.borrow();
        Ok(())
    }
}

#[tokio::test]
async fn every_event_is_flushed_as_it_happens() {
    let config = Config::from_yaml("actors: { a: { kind: impatient, thoughts: [go] } }").unwrap();
    let log = Flushed::default();
    let mut episode = Episode::from_config(&config, build, log.clone()).unwrap();
    // The observer hears of an event just before it is written, so every
    // earlier one is already on disk.
    let seen = Rc::new(RefCell::new(Vec::new()));
    episode.observe({
        let (seen, log) = (seen.clone(), log.clone());
        move |_| seen.borrow_mut().push(*log.flushed.borrow())
    });
    episode.start(pending()).await.unwrap();
    assert_eq!(*seen.borrow(), [0, 1, 2, 3, 4]);
}
