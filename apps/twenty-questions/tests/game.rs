//! Whole games, with a scripted host model and scripted players, on a
//! paused clock.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use free_agent::llm::{Chat, ChatError, Reply, Request, ToolCall, Turn};
use free_agent::{Actor, ActorSpec, Config, Context, Episode, Message, Status};
use free_agent_twenty_questions::classify::GRACE;
use free_agent_twenty_questions::kind;
use serde_json::{Value, json};

/// How the scripted host judges one message, by its text: `None` skips
/// it, which the host's model is not meant to do.
type Judge = dyn Fn(&str) -> Option<Value>;

/// A host model that classifies every new message in the transcript with
/// `judge`, and answers a one-off question (the secret) with `secret`.
struct Host {
    judge: Box<Judge>,
    secret: &'static str,
    /// How long each of its replies takes.
    delay: Duration,
    /// What the host's model was shown, one entry per call.
    calls: Rc<RefCell<Vec<Vec<Turn>>>>,
}

/// The `[name, id] text` labels of the user turns since the model last
/// spoke.
fn new_messages(turns: &[Turn]) -> Vec<(String, String)> {
    let since = turns
        .iter()
        .rposition(|t| matches!(t, Turn::Assistant { .. }))
        .map_or(0, |i| i + 1);
    turns[since..]
        .iter()
        .filter_map(|t| match t {
            Turn::User { content } => {
                let (label, text) = content.strip_prefix('[')?.split_once("] ")?;
                let (who, id) = label.split_once(", ")?;
                (who != "thought").then(|| (id.to_owned(), text.to_owned()))
            }
            Turn::Tool { content, .. } => {
                // "Not yet classified: bob/3. ..." asks again for those.
                let ids = content.strip_prefix("Not yet classified: ")?;
                let ids = ids.split(". ").next()?;
                Some((ids.to_owned(), String::new()))
            }
            Turn::Assistant { .. } => None,
        })
        .collect()
}

#[async_trait(?Send)]
impl Chat for Host {
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError> {
        tokio::time::sleep(self.delay).await;
        if request.tools.is_empty() {
            return Ok(Reply {
                text: Some(self.secret.into()),
                ..Reply::default()
            });
        }
        self.calls.borrow_mut().push(request.turns.to_vec());
        let mut classifications = Vec::new();
        for (id, text) in new_messages(request.turns) {
            if text.is_empty() {
                // Asked again for messages skipped before: chatter now.
                for id in id.split(", ") {
                    classifications.push(json!({ "message": id, "kind": "chatter" }));
                }
            } else if let Some(mut c) = (self.judge)(&text) {
                c["message"] = json!(id);
                classifications.push(c);
            }
        }
        Ok(Reply {
            tool_calls: vec![ToolCall {
                id: format!("c{}", self.calls.borrow().len()),
                name: "classify".into(),
                arguments: json!({ "classifications": classifications }),
            }],
            ..Reply::default()
        })
    }
}

/// A player that says each line of its script at its time, in seconds
/// from the start, and remembers what it hears.
struct Player {
    heard: Rc<RefCell<Vec<Message>>>,
}

#[async_trait(?Send)]
impl Actor for Player {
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

/// A finished game.
struct Game {
    result: anyhow::Result<()>,
    /// Every log line.
    lines: Vec<Value>,
    /// What the host said, in order.
    host: Vec<String>,
    /// How long it took.
    took: Duration,
    calls: Rc<RefCell<Vec<Vec<Turn>>>>,
}

impl Game {
    fn notes(&self) -> Vec<&Value> {
        self.lines
            .iter()
            .filter(|l| l["event"] == "log")
            .map(|l| &l["data"])
            .collect()
    }

    /// The ids of the players' messages, in the order they were said.
    fn players_said(&self) -> Vec<Value> {
        self.lines
            .iter()
            .filter(|l| {
                l["event"] == "send"
                    && l["message"]["from"] != "host"
                    && l["message"]["to"].is_null()
            })
            .map(|l| l["message"]["id"].clone())
            .collect()
    }

    fn announcements(&self) -> Vec<&str> {
        self.notes()
            .into_iter()
            .filter_map(|n| n["announce"].as_str())
            .collect()
    }
}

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

/// Plays a game whose host has `host_settings` (YAML flow mappings'
/// contents) and judges with `judge`, against players `alice` and `bob`
/// saying `script`: `(seconds, player, text)`.
async fn play(
    host_settings: &str,
    script: &[(u64, &str, &str)],
    judge: impl Fn(&str) -> Option<Value> + 'static,
) -> Game {
    play_slowly(host_settings, script, judge, Duration::from_millis(100)).await
}

/// As [`play`], with a host's model that takes `delay` to reply.
async fn play_slowly(
    host_settings: &str,
    script: &[(u64, &str, &str)],
    judge: impl Fn(&str) -> Option<Value> + 'static,
    delay: Duration,
) -> Game {
    let mut players = String::new();
    for name in ["alice", "bob"] {
        let lines: Vec<String> = script
            .iter()
            .filter(|(_, who, _)| *who == name)
            .map(|(at, _, say)| json!({ "at": at, "say": say }).to_string())
            .collect();
        players.push_str(&format!(
            "  {name}: {{ kind: player, thoughts: [{}] }}\n",
            lines.join(", ")
        ));
    }
    let yaml = format!(
        "actors:
  host: {{ kind: llm, prompt: [], tools: [classify], thoughts: [start], model: {{ endpoint: {{ base_url: http://localhost/v1 }}, model: m }}, {host_settings} }}
{players}"
    );
    let config = Config::from_yaml(&yaml).unwrap();
    let log = Log::default();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let judge: Rc<Judge> = Rc::new(judge);
    let episode = Episode::from_config(
        &config,
        |spec: &ActorSpec| -> anyhow::Result<Box<dyn Actor>> {
            match spec.kind {
                "player" => Ok(Box::new(Player {
                    heard: heard.clone(),
                })),
                _ => {
                    let judge = judge.clone();
                    let host = Host {
                        judge: Box::new(move |text| judge(text)),
                        secret: "A rubber duck.",
                        delay,
                        calls: calls.clone(),
                    };
                    kind().build_with(spec, Box::new(host))
                }
            }
        },
        log.clone(),
    )
    .unwrap();
    let began = tokio::time::Instant::now();
    let result = episode
        .start(tokio::time::sleep(Duration::from_secs(24 * 3600)))
        .await;
    let took = began.elapsed();
    let lines: Vec<Value> = std::str::from_utf8(&log.0.borrow())
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let host = lines
        .iter()
        .filter(|l| {
            l["event"] == "send" && l["message"]["from"] == "host" && l["message"]["to"].is_null()
        })
        .map(|l| l["message"]["payload"].as_str().unwrap().to_owned())
        .collect();
    Game {
        result,
        lines,
        host,
        took,
        calls,
    }
}

/// A judge that knows the object is a teapot: a message to the host
/// ("Host: …") is a guess if it says "is it a", and a question
/// otherwise; anything else is chatter.
fn teapot(text: &str) -> Option<Value> {
    let lower = text.to_lowercase();
    if !lower.starts_with("host:") {
        return Some(json!({ "kind": "chatter" }));
    }
    let yes = lower.contains("teapot") || lower.contains("kitchen");
    let kind = if lower.contains("is it a") {
        "guess"
    } else {
        "question"
    };
    let answer = if yes { "yes" } else { "no" };
    Some(json!({
        "addressed_to_host": true, "kind": kind, "answer": answer,
        "text": if yes { "Yes." } else { "No." },
    }))
}

#[tokio::test(start_paused = true)]
async fn the_players_win_by_naming_the_object() {
    let game = play(
        "secret: a teapot",
        &[
            (5, "alice", "Shall we ask if it's in the kitchen?"),
            (10, "bob", "Host: is it found in a kitchen?"),
            (20, "alice", "Host: is it a teapot?"),
        ],
        teapot,
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(
        game.host,
        [
            "I'm thinking of an object. You have 20 questions and 15m to find it. Put yes-or-no questions to me, the host; a guess counts as a question.",
            "Question 1: Yes. (19 left)",
            "Question 2: Yes! It was a teapot. You got it in 2.",
        ]
    );
    assert_eq!(
        game.announcements(),
        [
            "The object is a teapot. The game begins: 20 questions, 15m",
            "bob used question 1 (question); 19 left",
            "alice found it with question 2: a teapot",
        ]
    );
    let notes = game.notes();
    assert!(
        notes
            .iter()
            .any(|n| n["secret"] == "a teapot" && n["source"] == "config")
    );
    let statuses: Vec<Status> = notes.iter().filter_map(|n| Status::read(n)).collect();
    let used: Vec<&str> = statuses.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(
        used,
        [
            "0 of 20 questions used",
            "1 of 20 questions used",
            "2 of 20 questions used",
        ]
    );
    // The time left is the game's, not each question's.
    assert_eq!(statuses[0].ends_in_ms, Some(15 * 60 * 1000));
    assert!(statuses[2].ends_in_ms < statuses[0].ends_in_ms);
    // Every message was classified, chatter too.
    let classified: Vec<Value> = notes
        .iter()
        .filter_map(|n| n.get("classification"))
        .map(|c| c["message"].clone())
        .collect();
    assert_eq!(classified, game.players_said());
    assert_eq!(classified.len(), 3);
    // The log scores as the game went.
    let log: String = game.lines.iter().map(|l| format!("{l}\n")).collect();
    let scored = free_agent_twenty_questions::score::score(log.as_bytes(), None).unwrap();
    assert_eq!(
        scored.outcome,
        free_agent_twenty_questions::score::Outcome::Won
    );
    assert_eq!(scored.questions, 2);
    let stop = game.lines.last().unwrap();
    assert_eq!(
        (&stop["event"], &stop["by"]),
        (&json!("stop"), &json!("host"))
    );
    // The host's model was told the secret and the count.
    let ended = notes.iter().find(|n| n["outcome"] == "won").unwrap();
    assert_eq!(ended["questions"], 2);
}

#[tokio::test(start_paused = true)]
async fn the_host_wins_once_twenty_questions_are_used() {
    let script: Vec<(u64, &str, String)> = (1..=21)
        .map(|i| {
            (
                i * 10,
                if i % 2 == 0 { "bob" } else { "alice" },
                format!("Host: is it red, take {i}?"),
            )
        })
        .collect();
    let script: Vec<(u64, &str, &str)> = script
        .iter()
        .map(|(a, w, s)| (*a, *w, s.as_str()))
        .collect();
    let game = play("secret: a teapot", &script, teapot).await;
    game.result.as_ref().unwrap();
    assert_eq!(game.host[1], "Question 1: No. (19 left)");
    assert_eq!(game.host[19], "Question 19: No. (1 left)");
    assert_eq!(
        game.host.last().unwrap(),
        "Question 20: No. That was the last question, so I win. It was a teapot."
    );
    assert_eq!(game.host.len(), 21, "the 21st question is never answered");
    assert_eq!(game.took, Duration::from_millis(200_100));
    assert!(game.notes().iter().any(|n| n["outcome"] == "lost"));
}

#[tokio::test(start_paused = true)]
async fn the_host_wins_when_time_is_up() {
    // No secret in the settings: the host's model picks one.
    let game = play(
        "time_limit: 2m",
        &[(30, "alice", "Hmm, where to start?")],
        teapot,
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(
        game.took,
        Duration::from_secs(120) + Duration::from_millis(100)
    );
    assert_eq!(
        game.host.last().unwrap(),
        "Time's up, so I win. It was a rubber duck."
    );
    let notes = game.notes();
    assert!(
        notes
            .iter()
            .any(|n| n["secret"] == "a rubber duck" && n["source"] == "model")
    );
    assert!(notes.iter().any(|n| n["outcome"] == "time_up"));
    assert_eq!(
        game.host[0],
        "I'm thinking of an object. You have 20 questions and 2m to find it. Put yes-or-no questions to me, the host; a guess counts as a question."
    );
}

#[tokio::test(start_paused = true)]
async fn a_win_the_host_grants_without_the_name_is_disputed() {
    // This judge thinks any guess about a kettle is right.
    let lenient = |text: &str| {
        let mut c = teapot(text)?;
        if text.contains("kettle") {
            c["answer"] = json!("yes");
            c["text"] = json!("Yes, well done!");
        }
        Some(c)
    };
    let game = play(
        "secret: a teapot",
        &[
            (10, "bob", "Host: is it a kettle?"),
            (20, "alice", "Host: is it a teapot?"),
        ],
        lenient,
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(game.host[1], "Question 1: No. (19 left)");
    assert_eq!(
        game.host[2],
        "Question 2: Yes! It was a teapot. You got it in 2."
    );
    let kettle = &game.players_said()[0];
    assert!(game.notes().iter().any(|n| &n["disputed"] == kettle));
}

#[tokio::test(start_paused = true)]
async fn a_plain_guess_of_the_name_wins_whatever_the_hosts_model_says() {
    // This judge says No to everything, and calls the guess a question.
    let stubborn = |text: &str| {
        let mut c = teapot(text)?;
        c["kind"] = json!("question");
        c["answer"] = json!("no");
        c["text"] = json!("No.");
        Some(c)
    };
    let game = play(
        "secret: a teapot",
        &[
            (10, "bob", "Host: is it smaller than a teapot?"),
            (20, "alice", "Host: is it a teapot?"),
        ],
        stubborn,
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(
        game.host[1..],
        [
            "Question 1: No. (19 left)",
            "Question 2: Yes! It was a teapot. You got it in 2.",
        ]
    );
    let right = &game.players_said()[1];
    assert!(game.notes().iter().any(|n| &n["overruled"] == right));
}

#[tokio::test(start_paused = true)]
async fn players_proposing_the_name_to_each_other_do_not_win() {
    let game = play(
        "secret: a teapot, time_limit: 1m",
        &[(10, "bob", "Is it a teapot?")],
        teapot,
    )
    .await;
    game.result.as_ref().unwrap();
    assert!(game.notes().iter().any(|n| n["outcome"] == "time_up"));
}

#[tokio::test(start_paused = true)]
async fn a_guess_put_in_time_wins_though_judged_after() {
    let game = play_slowly(
        "secret: a teapot, time_limit: 1m",
        &[
            (55, "alice", "Host: is it a teapot?"),
            // Too late, and it makes the host's model start over.
            (62, "bob", "Host: is it alive?"),
        ],
        teapot,
        Duration::from_secs(10),
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(
        game.host[1..],
        ["Question 1: Yes! It was a teapot. You got it in 1."]
    );
    let notes = game.notes();
    let guess = &game.players_said()[0];
    assert!(
        notes
            .iter()
            .any(|n| n["time_up_waits_for"] == json!([guess]))
    );
    assert!(notes.iter().any(|n| n["outcome"] == "won"));
    assert_eq!(game.took, Duration::from_secs(75));
}

#[tokio::test(start_paused = true)]
async fn a_question_put_after_time_is_up_is_not_answered() {
    let game = play_slowly(
        "secret: a teapot, time_limit: 1m",
        &[
            // Names the object, but only between the players.
            (55, "alice", "Shall we try a teapot next?"),
            (62, "bob", "Host: is it a teapot?"),
        ],
        teapot,
        Duration::from_secs(10),
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(game.host[1..], ["Time's up, so I win. It was a teapot."]);
    assert!(game.notes().iter().any(|n| n["reason"] == "time is up"));
}

#[tokio::test(start_paused = true)]
async fn the_game_waits_only_so_long_past_its_time() {
    let game = play_slowly(
        "secret: a teapot, time_limit: 1m",
        &[(55, "alice", "Host: is it a teapot?")],
        teapot,
        Duration::from_secs(50),
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(game.took, Duration::from_secs(60) + GRACE);
    assert!(game.notes().iter().any(|n| n["outcome"] == "time_up"));
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_gives_the_name_away_is_cut_to_yes_or_no() {
    let leaky = |text: &str| {
        let mut c = teapot(text)?;
        if text.contains("pour") {
            c["answer"] = json!("yes");
            c["text"] = json!("Yes, you pour tea from a teapot.");
        }
        Some(c)
    };
    let game = play(
        "secret: a teapot, time_limit: 1m",
        &[(10, "bob", "Host: do you pour from it?")],
        leaky,
    )
    .await;
    game.result.as_ref().unwrap();
    assert_eq!(game.host[1], "Question 1: Yes. (19 left)");
    assert!(
        game.notes()
            .iter()
            .any(|n| n["leak_blocked"] == "Yes, you pour tea from a teapot.")
    );
}

#[tokio::test(start_paused = true)]
async fn a_skipped_message_is_asked_about_again() {
    // This judge skips chatter about cats.
    let forgetful = |text: &str| {
        if text.contains("cat") {
            None
        } else {
            teapot(text)
        }
    };
    let game = play(
        "secret: a teapot, time_limit: 1m",
        &[
            (10, "bob", "I like cats."),
            (10, "alice", "Host: is it alive?"),
        ],
        forgetful,
    )
    .await;
    game.result.as_ref().unwrap();
    let notes = game.notes();
    let said = game.players_said();
    let cats = said
        .iter()
        .find(|id| id.as_str().unwrap().starts_with("bob"))
        .unwrap();
    let alive = said
        .iter()
        .find(|id| id.as_str().unwrap().starts_with("alice"))
        .unwrap();
    assert!(notes.iter().any(|n| n["unclassified"] == json!([cats])));
    let classified: Vec<&Value> = notes
        .iter()
        .filter_map(|n| n.get("classification"))
        .map(|c| &c["message"])
        .collect();
    assert_eq!(classified, [alive, cats]);
    assert_eq!(game.host[1], "Question 1: No. (19 left)");
    // The model was called again at once, told what it missed.
    let calls = game.calls.borrow();
    let retry = calls.iter().find(|turns| {
        matches!(turns.last(), Some(Turn::Tool { content, .. }) if content.starts_with(&format!("Not yet classified: {}.", cats.as_str().unwrap())))
    });
    assert!(retry.is_some());
}

#[test]
fn the_example_configurations_build() {
    for (file, yaml) in [
        ("one-player.yaml", include_str!("../one-player.yaml")),
        ("three-players.yaml", include_str!("../three-players.yaml")),
    ] {
        let config = Config::from_yaml(yaml).unwrap();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let built = Episode::from_config(
            &config,
            |spec: &ActorSpec| {
                let host = Host {
                    judge: Box::new(teapot),
                    secret: "a teapot",
                    delay: Duration::ZERO,
                    calls: calls.clone(),
                };
                kind().build_with(spec, Box::new(host))
            },
            std::io::sink(),
        );
        assert!(built.is_ok(), "{file}: {:#}", built.err().unwrap());
    }
}
