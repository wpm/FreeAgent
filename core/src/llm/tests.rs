//! The LLM actor with scripted models, on a paused clock.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::rc::Rc;

use super::*;
use crate::{Config, Episode, Event};

/// One scripted reply: after `delay`, `reply` (or an error).
struct Step {
    delay: Duration,
    reply: Result<Reply, ChatError>,
}

/// What the scripted model was asked.
#[derive(Clone, Debug)]
struct Asked {
    system: String,
    turns: Vec<Turn>,
    tool_choice: ToolChoice,
    temperature: Option<f64>,
    tools: Vec<String>,
    /// The request as an endpoint would get it.
    body: Value,
}

/// A model that replies from a script, and remembers what it was asked.
/// Once the script runs out it calls `wait`.
#[derive(Clone, Default)]
struct Scripted {
    steps: Rc<RefCell<VecDeque<Step>>>,
    asked: Rc<RefCell<Vec<Asked>>>,
}

impl Scripted {
    fn then(&self, delay_s: u64, reply: Result<Reply, ChatError>) -> &Self {
        self.steps.borrow_mut().push_back(Step {
            delay: Duration::from_secs(delay_s),
            reply,
        });
        self
    }

    fn calls(&self, delay_s: u64, name: &str, arguments: Value) -> &Self {
        self.then(delay_s, Ok(call(name, arguments)))
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.borrow().clone()
    }
}

fn call(name: &str, arguments: Value) -> Reply {
    Reply {
        text: None,
        tool_calls: vec![ToolCall {
            id: format!("call-{name}"),
            name: name.into(),
            arguments,
        }],
        blocked: false,
        received: json!({ "usage": { "completion_tokens": 7 } }),
    }
}

#[async_trait(?Send)]
impl Chat for Scripted {
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError> {
        self.asked.borrow_mut().push(Asked {
            system: request.system.to_owned(),
            turns: request.turns.to_vec(),
            tool_choice: request.tool_choice,
            temperature: request.temperature,
            tools: request.tools.iter().map(|t| t.name.clone()).collect(),
            body: chat::body(request),
        });
        let step = self.steps.borrow_mut().pop_front();
        match step {
            Some(step) => {
                tokio::time::sleep(step.delay).await;
                step.reply
            }
            None => Ok(call("wait", json!({}))),
        }
    }
}

/// A plain actor that remembers what it hears. A thought `{at, say}` has
/// it broadcast `say` after `at` seconds.
struct Ear {
    heard: Rc<RefCell<Vec<Message>>>,
}

#[async_trait(?Send)]
impl Actor for Ear {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if !message.is_thought() {
            self.heard.borrow_mut().push(message);
        } else if let Some(at) = message.payload["at"].as_u64() {
            ctx.think_after(
                Duration::from_secs(at),
                json!({ "say": message.payload["say"] }),
            )?;
        } else {
            ctx.send(None, message.payload["say"].clone())?;
        }
        Ok(())
    }
}

/// A tool that sets a ten-second timer when it starts, and stops the run
/// when it goes off.
struct Alarm;

#[async_trait(?Send)]
impl Tool for Alarm {
    fn name(&self) -> &str {
        "alarm"
    }
    fn description(&self) -> String {
        "Never call this.".into()
    }
    fn parameters(&self) -> Value {
        json!({ "type": "object" })
    }
    fn instructions(&self) -> Option<String> {
        Some("An alarm is set.".into())
    }
    async fn start(&self, tc: &ToolContext<'_>) -> anyhow::Result<()> {
        tc.think_after(Duration::from_secs(10), "ring")
    }
    async fn call(&self, _: Value, _: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        Ok(ToolResult::done("Nothing happens."))
    }
    async fn thought(&self, data: Value, tc: &ToolContext<'_>) -> anyhow::Result<()> {
        tc.log(json!({ "rang": data }));
        tc.context().stop();
        Ok(())
    }
}

/// A tool that takes two seconds, and always asks for another call.
struct Fussy;

#[async_trait(?Send)]
impl Tool for Fussy {
    fn name(&self) -> &str {
        "fussy"
    }
    fn description(&self) -> String {
        "Never satisfied.".into()
    }
    fn parameters(&self) -> Value {
        json!({ "type": "object" })
    }
    async fn call(&self, _: Value, _: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok(ToolResult::again("Again."))
    }
}

/// A tool that asks the model a question on its own, and gives the answer.
struct Asker;

#[async_trait(?Send)]
impl Tool for Asker {
    fn name(&self) -> &str {
        "asker"
    }
    fn description(&self) -> String {
        "Ask yourself.".into()
    }
    fn parameters(&self) -> Value {
        json!({ "type": "object" })
    }
    async fn call(&self, _: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        Ok(ToolResult::again(tc.ask("What is it?").await?))
    }
}

/// A door that opens and shuts as `open` and `shut` are heard, and which the
/// model may walk through while it is open. It says how many times the door
/// had been moved when the model's call began, and how many by now.
#[derive(Default)]
struct Door(RefCell<Moves>);

#[derive(Default)]
struct Moves {
    open: bool,
    now: usize,
    asked: usize,
}

#[async_trait(?Send)]
impl Tool for Door {
    fn name(&self) -> &str {
        "door"
    }
    fn description(&self) -> String {
        "Walk through the door.".into()
    }
    fn parameters(&self) -> Value {
        json!({ "type": "object" })
    }
    fn instructions(&self) -> Option<String> {
        self.offered().then(|| "The door is open.".into())
    }
    fn offered(&self) -> bool {
        self.0.borrow().open
    }
    fn asking(&self) {
        let mut moves = self.0.borrow_mut();
        moves.asked = moves.now;
    }
    fn heard(&self, message: &Message, _: &ToolContext<'_>) {
        let mut moves = self.0.borrow_mut();
        moves.now += 1;
        moves.open = message.payload == "open";
    }
    async fn call(&self, _: Value, _: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        let moves = self.0.borrow();
        Ok(ToolResult::done(format!(
            "asked at {}, now {}",
            moves.asked, moves.now
        )))
    }
}

/// A log the test can read back.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Every event.
    fn events(&self) -> Vec<Event> {
        std::str::from_utf8(&self.0.borrow())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The data of every `log` event.
    fn notes(&self) -> Vec<Value> {
        std::str::from_utf8(&self.0.borrow())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["event"] == "log")
            .map(|l| l["data"].clone())
            .collect()
    }
}

const MODEL: &str = "{ endpoint: { base_url: http://localhost/v1 }, model: m }";

/// A run of `yaml`, whose `llm` actors talk to `models` and whose `ear`
/// actor hears for the test. Stops after an hour, unless something stops
/// it first.
struct Run {
    heard: Rc<RefCell<Vec<Message>>>,
    log: Log,
}

fn run(
    yaml: &str,
    models: &BTreeMap<&str, Scripted>,
) -> (Run, impl Future<Output = anyhow::Result<()>> + use<>) {
    let config = Config::from_yaml(yaml).unwrap();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Log::default();
    let kind = Kind::new()
        .tool("alarm", |_| Ok(Box::new(Alarm)))
        .tool("fussy", |_| Ok(Box::new(Fussy)))
        .tool("asker", |_| Ok(Box::new(Asker)))
        .tool("door", |_| Ok(Box::new(Door::default())));
    let episode = Episode::from_config(
        &config,
        |spec: &ActorSpec| -> anyhow::Result<Box<dyn Actor>> {
            match spec.kind {
                "ear" => Ok(Box::new(Ear {
                    heard: heard.clone(),
                })),
                _ => {
                    let chat = models.get(spec.name).cloned().unwrap_or_default();
                    kind.build_with(spec, Box::new(chat))
                }
            }
        },
        log.clone(),
    )
    .unwrap();
    let done = episode.start(tokio::time::sleep(Duration::from_secs(3600)));
    (Run { heard, log }, done)
}

fn said(heard: &[Message]) -> Vec<(String, Value)> {
    heard
        .iter()
        .map(|m| (m.from.clone(), m.payload.clone()))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn say_broadcasts_and_the_model_sees_its_prompt_and_its_messages() {
    let a = Scripted::default();
    a.calls(1, "say", json!({ "text": "hello" }));
    let yaml = format!(
        "prompts: {{ nice: Be nice., brief: Be brief. }}
defaults: {{ model: {MODEL} }}
actors:
  a: {{ kind: llm, prompt: [nice, brief], tools: [say, wait], thoughts: [go] }}
  b: {{ kind: ear }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    assert_eq!(said(&run.heard.borrow()), [("a".into(), json!("hello"))]);
    assert!(run.heard.borrow()[0].is_broadcast());
    let asked = a.asked();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0]
            .system
            .starts_with("Be nice.\n\nBe brief.\n\nYour name is a. The others here are b.")
    );
    assert_eq!(
        asked[0].turns,
        [Turn::User {
            content: "[thought, a/1] go".into()
        }]
    );
    assert_eq!(asked[0].tool_choice, ToolChoice::Required);
    assert_eq!(asked[0].tools, ["say", "wait"]);
    let notes = run.log.notes();
    assert_eq!(notes[1]["tool_call"]["name"], "say");
}

#[tokio::test(start_paused = true)]
async fn wait_says_nothing_and_the_next_message_is_labelled_with_its_sender() {
    let a = Scripted::default();
    a.calls(1, "wait", json!({}));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say, wait], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: hi }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    assert!(run.heard.borrow().is_empty());
    let asked = a.asked();
    assert_eq!(asked.len(), 2);
    let last = asked[1].turns.last().unwrap();
    assert_eq!(
        last,
        &Turn::User {
            content: "[b, b/3] hi".into()
        }
    );
    // Its own wait, and the wait's result, are in its transcript.
    assert!(
        matches!(&asked[1].turns[1], Turn::Assistant { tool_calls, .. } if tool_calls[0].name == "wait")
    );
    assert_eq!(
        asked[1].turns[2],
        Turn::Tool {
            tool_call_id: "call-wait".into(),
            content: "Waiting.".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn messages_during_a_call_are_coalesced_and_the_stale_draft_reconsidered() {
    let a = Scripted::default();
    // The first call takes 10 seconds; b and c speak during it.
    a.calls(10, "say", json!({ "text": "draft" }))
        .calls(1, "say", json!({ "text": "final" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say, wait], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 3, say: one }}] }}
  c: {{ kind: ear, thoughts: [{{ at: 6, say: two }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    let from_a: Vec<Value> = said(&run.heard.borrow())
        .into_iter()
        .filter(|(from, _)| from == "a")
        .map(|(_, p)| p)
        .collect();
    // b and c each hear "final"; nobody hears the draft.
    assert_eq!(from_a, [json!("final"), json!("final")]);
    let asked = a.asked();
    assert_eq!(asked.len(), 2, "one call for both messages");
    assert_eq!(
        &asked[1].turns,
        &[
            Turn::User {
                content: "[thought, a/1] go".into()
            },
            Turn::User {
                content: "[b, b/3] one".into()
            },
            Turn::User {
                content: "[c, c/3] two".into()
            },
        ]
    );
    let notes = run.log.notes();
    let reconsider = notes
        .iter()
        .find(|n| n.get("reconsider").is_some())
        .unwrap();
    assert_eq!(reconsider["reconsider"]["arrived"], json!(["b/3", "c/3"]));
    assert_eq!(
        reconsider["reconsider"]["draft"]["tool_calls"][0]["arguments"]["text"],
        "draft"
    );
}

#[tokio::test(start_paused = true)]
async fn without_reconsidering_the_reply_stands_and_what_arrived_is_answered_next() {
    let a = Scripted::default();
    // The first call takes 10 seconds; b and c speak during it.
    a.calls(10, "say", json!({ "text": "first" }))
        .calls(1, "say", json!({ "text": "second" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say, wait], model: {MODEL}, reconsider: false, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 3, say: one }}] }}
  c: {{ kind: ear, thoughts: [{{ at: 6, say: two }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    let from_a: Vec<Value> = said(&run.heard.borrow())
        .into_iter()
        .filter(|(from, _)| from == "a")
        .map(|(_, p)| p)
        .collect();
    assert_eq!(
        from_a,
        [
            json!("first"),
            json!("first"),
            json!("second"),
            json!("second")
        ]
    );
    let asked = a.asked();
    assert_eq!(asked.len(), 2, "one call for both messages");
    assert_eq!(
        &asked[1].turns[2..],
        &[
            Turn::Tool {
                tool_call_id: "call-say".into(),
                content: "Said.".into()
            },
            Turn::User {
                content: "[b, b/3] one".into()
            },
            Turn::User {
                content: "[c, c/3] two".into()
            },
        ]
    );
    assert!(
        !run.log
            .notes()
            .iter()
            .any(|n| n.get("reconsider").is_some())
    );
}

#[tokio::test(start_paused = true)]
async fn without_reconsidering_what_arrived_as_nudging_ended_is_still_heard() {
    let a = Scripted::default();
    for _ in 0..=MAX_NUDGES {
        a.then(1, Ok(Reply::default()));
    }
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [wait], model: {MODEL}, reconsider: false, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 3, say: hello }}] }}"
    );
    // The last of the four calls runs from 3s to 4s.
    let (_, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    let asked = a.asked();
    assert_eq!(asked.len(), MAX_NUDGES + 2);
    assert_eq!(
        asked.last().unwrap().turns.last().unwrap(),
        &Turn::User {
            content: "[b, b/3] hello".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_tool_is_offered_only_while_it_says_so_and_knows_when_its_call_began() {
    let a = Scripted::default();
    a.calls(0, "door", json!({})) // shut
        .calls(0, "wait", json!({}))
        .calls(10, "door", json!({})) // open at 5s, shut again at 7s
        .calls(0, "wait", json!({}));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [door, wait], model: {MODEL}, reconsider: false, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: open }}, {{ at: 7, say: shut }}] }}"
    );
    let (_, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    let asked = a.asked();
    let offered: Vec<&[String]> = asked.iter().map(|a| a.tools.as_slice()).collect();
    let shut = ["wait".to_owned()];
    let open = ["door".to_owned(), "wait".to_owned()];
    assert_eq!(offered, [&shut[..], &shut, &open, &shut]);
    let results: Vec<&str> = asked[3]
        .turns
        .iter()
        .filter_map(|turn| match turn {
            Turn::Tool { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        results,
        [
            "door is not available now.",
            "Waiting.",
            // It was on offer when the call began, so it runs, and can tell
            // that the door has moved since.
            "asked at 1, now 2"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_message_heard_as_the_actor_gives_up_on_its_tools_is_not_lost() {
    // Each round takes a second for the model and two for the tool, so the
    // last call before giving up runs from 16s to 18s. b speaks during it.
    let a = Scripted::default();
    for _ in 0..=MAX_CALLS_AGAIN {
        a.calls(1, "fussy", json!({}));
    }
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [fussy, wait], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 17, say: hello }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    assert!(run.log.notes().iter().any(|n| n.get("gave_up").is_some()));
    let asked = a.asked();
    assert_eq!(asked.len(), MAX_CALLS_AGAIN + 2);
    assert_eq!(
        asked.last().unwrap().turns.last().unwrap(),
        &Turn::User {
            content: "[b, b/3] hello".into()
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_reply_with_no_tool_call_is_asked_again() {
    let a = Scripted::default();
    a.then(
        1,
        Ok(Reply {
            text: Some("Hmm.".into()),
            ..Reply::default()
        }),
    )
    .calls(1, "say", json!({ "text": "ok" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(said(&run.heard.borrow()), [("a".into(), json!("ok"))]);
    let asked = a.asked();
    assert_eq!(
        asked[1].turns.last().unwrap(),
        &Turn::User {
            content: "(Reply by calling one of your tools.)".into()
        }
    );
    assert!(
        run.log
            .notes()
            .iter()
            .any(|n| n.get("no_tool_call").is_some())
    );
}

#[tokio::test(start_paused = true)]
async fn an_empty_reply_is_asked_again_and_never_sent_back() {
    let a = Scripted::default();
    a.then(1, Ok(Reply::default()))
        .calls(1, "say", json!({ "text": "ok" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(said(&run.heard.borrow()), [("a".into(), json!("ok"))]);
    let sent: Vec<Value> = a.asked().iter().map(|a| a.body.clone()).collect();
    let roles: Vec<&Value> = sent[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["role"])
        .collect();
    // The thought, then the note asking for a tool call.
    assert_eq!(roles, ["system", "user", "user"]);
    assert_eq!(rebuild(&run.log.events(), "a"), sent);
}

fn blocked() -> Result<Reply, ChatError> {
    Ok(Reply {
        blocked: true,
        ..Reply::default()
    })
}

#[tokio::test(start_paused = true)]
async fn a_blocked_reply_drops_what_it_answered_and_is_asked_once_more() {
    let a = Scripted::default();
    a.calls(1, "wait", json!({}))
        .then(1, blocked()) // to "one", at 5s
        .calls(1, "say", json!({ "text": "ok" }))
        .then(1, blocked()) // to "two", at 10s
        .then(1, blocked()) // and again: it is stuck
        .calls(1, "say", json!({ "text": "back" })); // to "three", at 20s
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say, wait], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: one }}, {{ at: 10, say: two }}, {{ at: 20, say: three }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(
        said(&run.heard.borrow()),
        [("a".into(), json!("ok")), ("a".into(), json!("back"))]
    );

    // What the model was told in each call, its tools' results aside.
    let told: Vec<Vec<String>> = a
        .asked()
        .iter()
        .map(|asked| {
            asked
                .turns
                .iter()
                .filter_map(|turn| match turn {
                    Turn::User { content } => Some(content.rsplit("] ").next().unwrap().to_owned()),
                    _ => None,
                })
                .collect()
        })
        .collect();
    let told: Vec<Vec<&str>> = told
        .iter()
        .map(|call| call.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(
        told,
        [
            vec!["go"],
            vec!["go", "one"],
            vec!["go", MISSED],
            vec!["go", MISSED, "two"],
            vec!["go", MISSED, MISSED],
            vec!["go", MISSED, MISSED, "three"],
        ]
    );

    let notes = run.log.notes();
    let dropped: Vec<usize> = notes
        .iter()
        .filter_map(|n| Some(n.get("blocked")?["dropped"].as_array()?.len()))
        .collect();
    assert_eq!(dropped, [1, 1, 0]);
    // The second of two blocks in a row is not announced.
    let announced = notes.iter().filter(|n| n.get("announce").is_some());
    assert_eq!(announced.count(), 2);
    let sent: Vec<Value> = a.asked().iter().map(|a| a.body.clone()).collect();
    assert_eq!(rebuild(&run.log.events(), "a"), sent);
}

#[tokio::test(start_paused = true)]
async fn an_endpoint_that_refuses_forced_tool_calls_is_asked_without_forcing() {
    let a = Scripted::default();
    a.then(
        0,
        Err(ChatError::ToolChoiceRefused("no forced tools".into())),
    )
    .calls(1, "say", json!({ "text": "ok" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(said(&run.heard.borrow()), [("a".into(), json!("ok"))]);
    let choices: Vec<ToolChoice> = a.asked().iter().map(|a| a.tool_choice).collect();
    assert_eq!(choices, [ToolChoice::Required, ToolChoice::Auto]);
    assert!(run.log.notes().iter().any(|n| n["tool_choice"] == "auto"));
}

#[tokio::test(start_paused = true)]
async fn a_refused_temperature_is_left_out_from_then_on_and_announced_once() {
    let a = Scripted::default();
    a.then(
        0,
        Err(ChatError::TemperatureRefused("no temperature".into())),
    )
    .calls(1, "say", json!({ "text": "ok" }))
    .calls(1, "say", json!({ "text": "still ok" }));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say], model: {MODEL}, temperature: 0.7, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: again }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(
        said(&run.heard.borrow()),
        [("a".into(), json!("ok")), ("a".into(), json!("still ok"))]
    );
    let temperatures: Vec<Option<f64>> = a.asked().iter().map(|a| a.temperature).collect();
    assert_eq!(temperatures, [Some(0.7), None, None]);
    let mut notes = run.log.notes();
    notes.retain(|n| n.get("announce").is_some());
    assert_eq!(
        notes,
        [json!({
            "announce": "a's temperature of 0.7 is ignored: m refused it.",
            "temperature": null,
            "refused": "no temperature",
        })]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_that_may_pass_is_retried_and_one_that_will_not_stops_the_run() {
    let a = Scripted::default();
    a.then(0, Err(ChatError::Transient(anyhow::anyhow!("busy"))))
        .calls(0, "say", json!({ "text": "ok" }))
        .then(0, Err(ChatError::Fatal(anyhow::anyhow!("bad request"))));
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [say], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: again }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    let error = format!("{:#}", done.await.unwrap_err());
    assert!(error.contains("bad request"), "{error}");
    assert_eq!(said(&run.heard.borrow()), [("a".into(), json!("ok"))]);
}

#[tokio::test(start_paused = true)]
async fn tools_start_add_instructions_and_get_their_own_thoughts() {
    let a = Scripted::default();
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [alarm, wait], model: {MODEL}, thoughts: [go] }}"
    );
    let began = tokio::time::Instant::now();
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(10));
    assert!(a.asked()[0].system.ends_with("An alarm is set."));
    let notes = run.log.notes();
    assert_eq!(
        notes.last().unwrap(),
        &json!({ "tool": "alarm", "rang": "ring" })
    );
}

/// The thoughts in the transcript the model was last shown.
fn thoughts(a: &Scripted) -> Vec<String> {
    a.asked()
        .last()
        .unwrap()
        .turns
        .iter()
        .filter_map(|turn| match turn {
            Turn::User { content } => content.strip_prefix("[thought, ").map(str::to_owned),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_thought_comes_back_at_once_or_after_its_delay_and_nobody_else_hears_it() {
    let a = Scripted::default();
    a.calls(0, "think", json!({ "text": "bob is lying" }))
        .calls(
            0,
            "think",
            json!({ "text": "time to speak", "after": 90.5 }),
        );
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [think, alarm, wait], model: {MODEL}, thoughts: [go] }}
  b: {{ kind: ear }}"
    );
    // The alarm stops the run ten seconds in: only the first is back.
    let (_, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(thoughts(&a), ["a/1] go", "a/2] bob is lying"]);

    let a = Scripted::default();
    a.calls(0, "think", json!({ "text": "later", "after": 90.5 }));
    let yaml = yaml.replace("alarm, ", "");
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(thoughts(&a), ["a/1] go", "a/2] later"]);
    assert!(run.heard.borrow().is_empty());
    let log = String::from_utf8(run.log.0.borrow().clone()).unwrap();
    assert!(log.contains(r#""delay_ms":90500"#), "{log}");
}

#[tokio::test(start_paused = true)]
async fn an_actor_may_think_as_many_times_in_a_row_as_it_likes() {
    let a = Scripted::default();
    for n in 0..200 {
        a.calls(0, "think", json!({ "text": n.to_string() }));
    }
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [think, wait], model: {MODEL}, thoughts: [go] }}"
    );
    let (_, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    assert_eq!(a.asked().len(), 201);
    assert_eq!(thoughts(&a).len(), 201);
}

#[tokio::test(start_paused = true)]
async fn a_thought_that_makes_no_sense_is_the_models_mistake() {
    for arguments in [
        json!({ "text": " " }),
        json!({}),
        json!({ "text": "x", "after": -1 }),
        json!({ "text": "x", "after": "soon" }),
        json!({ "text": "x", "after": 1e300 }),
    ] {
        let a = Scripted::default();
        a.calls(0, "think", arguments.clone());
        let yaml = format!(
            "actors:
  a: {{ kind: llm, tools: [think, wait], model: {MODEL}, thoughts: [go] }}"
        );
        let (_, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
        done.await.unwrap();
        assert_eq!(thoughts(&a), ["a/1] go"], "{arguments}");
        let asked = a.asked();
        assert!(
            matches!(asked[1].turns.last(), Some(Turn::Tool { content, .. }) if content.starts_with("Nothing was noted")),
            "{arguments}"
        );
    }
}

/// The JSON of every request `actor`'s model answered, rebuilt from
/// nothing but the log's events, as [`record`] says.
fn rebuild(events: &[Event], actor: &str) -> Vec<Value> {
    let mut messages = BTreeMap::new();
    let mut results = BTreeMap::new();
    let mut system = String::new();
    let mut turns = Vec::new();
    let mut requests = Vec::new();
    for event in events {
        let data = match event {
            Event::Send { message, .. } => {
                messages.insert(message.id.clone(), message.clone());
                continue;
            }
            Event::Log { actor: by, data } if by == actor => data,
            _ => continue,
        };
        if let Some(result) = data.get("tool_result") {
            let text = |key: &str| result[key].as_str().unwrap().to_owned();
            results.insert(text("id"), text("content"));
        }
        let Some(call) = data.get("model_call") else {
            continue;
        };
        let call: ModelCall = serde_json::from_value(call.clone()).unwrap();
        let mut request = Request {
            model: &call.model,
            system: "",
            turns: &[],
            tools: &call.tools,
            tool_choice: call.tool_choice,
            temperature: call.temperature,
            max_tokens: call.max_tokens,
        };
        if let Some(content) = call.question {
            let asked = [Turn::User { content }];
            request.turns = &asked;
            requests.push(chat::body(&request));
            continue;
        }
        system = call.system.unwrap_or(system);
        turns.extend(call.added.into_iter().map(|added| match added {
            Added::Message(id) => Turn::User {
                content: label(&messages[&id]),
            },
            Added::ToolResult(id) => Turn::Tool {
                content: results[&id].clone(),
                tool_call_id: id,
            },
            Added::Note(content) => Turn::User { content },
        }));
        request.system = &system;
        request.turns = &turns;
        requests.push(chat::body(&request));
        match call.outcome {
            Outcome::ActedOn | Outcome::AskedAgain => turns.push(Turn::Assistant {
                content: call.reply.text,
                tool_calls: call.reply.tool_calls,
            }),
            Outcome::ThrownAway => {}
            Outcome::Blocked => {
                let answered = turns
                    .iter()
                    .rposition(|turn| matches!(turn, Turn::Assistant { .. }))
                    .map_or(0, |last| last + 1);
                let unanswered = turns.split_off(answered);
                turns.extend(
                    unanswered
                        .into_iter()
                        .filter(|turn| !matches!(turn, Turn::User { .. })),
                );
            }
        }
    }
    requests
}

#[tokio::test(start_paused = true)]
async fn every_request_can_be_rebuilt_from_the_log_alone() {
    let a = Scripted::default();
    a.then(0, Err(ChatError::TemperatureRefused("no".into())))
        .calls(10, "say", json!({ "text": "a stale draft" })) // b opens the door
        .calls(1, "door", json!({}))
        .then(
            1,
            Ok(Reply {
                text: Some("Hmm.".into()),
                ..Reply::default()
            }),
        ) // asked again
        .calls(1, "nonsense", json!("not an object"))
        .calls(1, "think", json!({ "text": "again", "after": 5 }));
    // The door opening adds to the system prompt, and its shutting takes
    // that away.
    let yaml = format!(
        "prompts: {{ nice: Be nice. }}
actors:
  a: {{ kind: llm, prompt: [nice], tools: [say, door, think, wait], model: {MODEL}, temperature: 0.5, max_tokens: 9, thoughts: [{{ do: go }}] }}
  b: {{ kind: ear, thoughts: [{{ at: 5, say: open }}, {{ at: 30, say: {{ not: text }} }}] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();

    // The refused request got no reply, so the log has only its refusal.
    let sent: Vec<Value> = a.asked()[1..].iter().map(|a| a.body.clone()).collect();
    assert_eq!(rebuild(&run.log.events(), "a"), sent);

    let calls: Vec<ModelCall> = run
        .log
        .notes()
        .iter()
        .filter_map(|n| serde_json::from_value(n.get("model_call")?.clone()).ok())
        .collect();
    let outcomes: Vec<Outcome> = calls.iter().map(|c| c.outcome).collect();
    assert_eq!(outcomes[0], Outcome::ThrownAway);
    assert_eq!(outcomes[1], Outcome::ActedOn);
    assert!(outcomes.contains(&Outcome::AskedAgain));
    assert_eq!(calls[0].latency_ms, 10_000);
    assert_eq!(calls[0].temperature, None);
    assert_eq!(calls[0].received["usage"]["completion_tokens"], 7);
    let systems: Vec<bool> = calls.iter().map(|c| c.system.is_some()).collect();
    // At first, once the door is open, once it is shut, and not after.
    assert_eq!(systems[..4], [true, true, true, false]);
}

#[tokio::test(start_paused = true)]
async fn a_question_a_tool_asks_is_logged_whole() {
    let a = Scripted::default();
    a.calls(0, "asker", json!({}));
    a.then(
        2,
        Ok(Reply {
            text: Some("A duck.".into()),
            ..Reply::default()
        }),
    );
    let yaml = format!(
        "actors:
  a: {{ kind: llm, tools: [asker, wait], model: {MODEL}, thoughts: [go] }}"
    );
    let (run, done) = run(&yaml, &BTreeMap::from([("a", a.clone())]));
    done.await.unwrap();
    let sent: Vec<Value> = a.asked().iter().map(|a| a.body.clone()).collect();
    assert_eq!(sent.len(), 3);
    assert_eq!(rebuild(&run.log.events(), "a"), sent);
}

#[test]
fn bad_settings_are_errors_that_name_the_actor() {
    let kind = Kind::new();
    for (yaml, expected) in [
        (
            "actors: { a: { kind: llm, tools: [say] } }",
            "\"a\" has no model",
        ),
        (
            &format!("actors: {{ a: {{ kind: llm, model: {MODEL}, prompt: [nope] }} }}") as &str,
            "prompt part, \"nope\"",
        ),
        (
            &format!("actors: {{ a: {{ kind: llm, model: {MODEL}, tools: [fly] }} }}"),
            "tool, \"fly\"",
        ),
        (
            "actors: { a: { kind: llm, temperature: hot } }",
            "\"a\"'s settings",
        ),
    ] {
        let config = Config::from_yaml(yaml).unwrap();
        let spec = ActorSpec::new("a", &config).unwrap();
        let Err(error) = kind.build_with(&spec, Box::new(Scripted::default())) else {
            panic!("built {yaml}");
        };
        let error = format!("{error:#}");
        assert!(error.contains(expected), "{yaml}: {error}");
    }
}
