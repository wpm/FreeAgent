//! Werewolf played by `llm` players whose models are fakes: what each is
//! shown, and what each must never be.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use free_agent::llm::{Chat, ChatError, KIND, Kind, Reply, Request, ToolCall, Turn, label};
use free_agent::names::NAMES;
use free_agent::social::{Act, Change, Told};
use free_agent::{Actor, ActorSpec, Config, Deal, Episode, Event, Players};
use free_agent_werewolf::Role::{self, Doctor, Seer, Villager, Werewolf};
use free_agent_werewolf::build;
use serde_json::{Value, json};

/// Everything a player's model was shown, a call at a time.
type Shown = Rc<RefCell<BTreeMap<String, Vec<String>>>>;

/// A model with simple habits. Offered both `speak` and `vote`, it speaks
/// first and votes next; it never does either twice in one phase. A
/// werewolf hunts the last player it may, and by day everyone votes for the
/// first player on `suspects` it may.
struct Brain {
    name: String,
    role: Role,
    suspects: &'static [&'static str],
    /// How many seconds each call takes, unless it is in `slow`.
    delay: u64,
    /// The calls that take longer, by their number, and how long.
    slow: &'static [(u32, u64)],
    calls: Cell<u32>,
    shown: Shown,
}

/// The words a werewolf says at night, and nobody else may hear.
const HOWL: &str = "Tonight we feast on";

impl Brain {
    /// What it does when shown `request`.
    fn act(&self, request: &Request<'_>) -> (&'static str, Value) {
        let tool = |name: &str| request.tools.iter().find(|t| t.name == name);
        // What it has done since the last phase began.
        let since = request
            .turns
            .iter()
            .rposition(|turn| {
                matches!(turn, Turn::User { content }
                    if content.contains(" falls.") || content.contains(" begins."))
            })
            .unwrap_or(0);
        let done = |name: &str| {
            request.turns[since..].iter().any(|turn| {
                matches!(turn, Turn::Assistant { tool_calls, .. }
                    if tool_calls.iter().any(|c| c.name == name))
            })
        };
        let options: Vec<&str> = tool("vote")
            .and_then(|vote| vote.parameters["properties"]["choice"]["enum"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let night = tool("vote").is_some_and(|vote| vote.description.contains("tonight"));
        let choice = match (night, self.role) {
            (true, Werewolf) => options.last(),
            (true, Doctor | Seer | Villager) => options.first(),
            (false, _) => self
                .suspects
                .iter()
                .find_map(|suspect| options.iter().find(|o| *o == suspect)),
        };
        if tool("speak").is_some() && !done("speak") {
            let text = if night {
                format!("{HOWL} {}.", choice.unwrap_or(&"nobody"))
            } else {
                format!(
                    "{} here. I do not trust {}.",
                    self.name,
                    choice.unwrap_or(&"anyone")
                )
            };
            return ("speak", json!({ "text": text }));
        }
        match choice {
            Some(choice) if !done("vote") => ("vote", json!({ "choice": choice })),
            _ => ("wait", json!({})),
        }
    }
}

#[async_trait(?Send)]
impl Chat for Brain {
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError> {
        let call = self.calls.get();
        self.calls.set(call + 1);
        self.shown
            .borrow_mut()
            .entry(self.name.clone())
            .or_default()
            .push(format!("{request:?}"));
        let (name, arguments) = self.act(request);
        let delay = self.slow.iter().find(|(n, _)| *n == call);
        let delay = delay.map_or(self.delay, |(_, seconds)| *seconds);
        tokio::time::sleep(Duration::from_secs(delay)).await;
        Ok(Reply {
            tool_calls: vec![ToolCall {
                id: format!("c{call}"),
                name: name.into(),
                arguments,
            }],
            ..Reply::default()
        })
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

/// Alice, Bob, Carol, Dave, Eve, Frank and Grace.
const ROLES: [Role; 7] = [
    Werewolf, Werewolf, Doctor, Seer, Villager, Villager, Villager,
];

/// A finished game.
struct Ended {
    deal: Deal<Role>,
    shown: BTreeMap<String, Vec<String>>,
    events: Vec<Event>,
}

/// Plays the example in `yaml`, with Bob's calls in `slow` slower than the
/// rest.
async fn play(yaml: &str, slow: &'static [(u32, u64)]) -> Ended {
    let config = Config::from_yaml(yaml).unwrap();
    let deal = Players::new(&config).unwrap().give(&ROLES).unwrap();
    let shown = Shown::default();
    let log = Log::default();
    let make = |spec: &ActorSpec, deal: &Deal<Role>| -> anyhow::Result<Box<dyn Actor>> {
        if spec.kind != KIND {
            return build(spec, deal);
        }
        let brain = Brain {
            name: spec.name.to_owned(),
            role: deal.role(spec.name).unwrap(),
            suspects: &["Alice", "Bob"],
            delay: 2,
            slow: if spec.name == "Bob" { slow } else { &[] },
            calls: Cell::new(0),
            shown: shown.clone(),
        };
        Kind::new().build_with(spec, Box::new(brain))
    };
    Episode::from_deal(&config, &deal, make, log.clone())
        .unwrap()
        .start(tokio::time::sleep(Duration::from_secs(24 * 3600)))
        .await
        .unwrap();
    let events: Vec<Event> = std::str::from_utf8(&log.0.borrow())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(matches!(events.last(), Some(Event::Stop { by: Some(by) }) if by == "environment"));
    Ended {
        deal,
        shown: shown.take(),
        events,
    }
}

const SEVEN: &str = include_str!("../seven-players.yaml");
const TWO_MODELS: &str = include_str!("../two-models.yaml");

impl Ended {
    fn facts(&self, key: &str) -> Vec<Value> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Log { data, .. } => data.get(key).cloned(),
                _ => None,
            })
            .collect()
    }

    /// Every message the environment sent players, and to whom.
    fn sent(&self) -> impl Iterator<Item = (Told, &BTreeSet<String>)> {
        self.events.iter().filter_map(|event| match event {
            Event::Send {
                message,
                recipients,
            } if message.from == "environment" => Some((Told::read(&message.payload)?, recipients)),
            _ => None,
        })
    }

    fn is_wolf(&self, name: &str) -> bool {
        self.deal.role(name) == Some(Werewolf)
    }

    /// That no player was ever sent, or its model shown, anything it should
    /// not see.
    fn check_secrets(&self) {
        let mut by_night = true;
        for (told, to) in self.sent() {
            // Phases change in the messages that say so.
            if told.text.contains(" falls.") {
                by_night = true;
            } else if told.text.contains(" begins.") {
                by_night = false;
            }
            let wolves = to.iter().all(|name| self.is_wolf(name));
            if told.speaker.is_some() {
                assert_eq!(told.words().contains(HOWL), by_night, "{told:?}");
                assert!(wolves || !by_night, "{told:?} to {to:?}");
            }
            for change in &told.changes {
                match change {
                    Change::Voted { ballot, .. } => {
                        assert!(
                            ballot.starts_with("banish") || (ballot.starts_with("hunt") && wolves),
                            "{told:?} to {to:?}"
                        );
                    }
                    Change::MayVote { ballot, .. } => {
                        let role = |role| to.iter().all(|n| self.deal.role(n) == Some(role));
                        assert!(
                            ballot.starts_with("banish")
                                || (ballot.starts_with("hunt") && wolves)
                                || (ballot.starts_with("protect") && role(Doctor))
                                || (ballot.starts_with("check") && role(Seer)),
                            "{told:?} to {to:?}"
                        );
                    }
                    Change::MaySpeak { discussion } => {
                        assert!(discussion.starts_with("village") || wolves);
                    }
                    Change::Closed { .. } | Change::Result { .. } => {}
                }
            }
        }
        for (name, calls) in &self.shown {
            let all = calls.join("\n");
            let role = self.deal.role(name).unwrap();
            assert_eq!(all.contains(HOWL), role == Werewolf, "{name}");
            // Its own role, and nobody else's, by the environment's word.
            for (words, of) in [
                ("You are a werewolf. The other", Werewolf),
                ("You are a doctor.", Doctor),
                ("You are a seer.", Seer),
                ("You are a villager.", Villager),
            ] {
                assert_eq!(all.contains(words), role == of, "{name}: {words}");
            }
            let finding = NAMES[..ROLES.len()].iter().any(|other| {
                ["is a werewolf.", "is not a werewolf."]
                    .iter()
                    .any(|words| all.contains(&format!("{other} {words}")))
            });
            assert_eq!(finding, role == Seer, "{name}");
            // Nothing of how the game is set up.
            for word in ["display", "purple", "settle"] {
                assert!(!all.contains(word), "{name}: {word}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn models_play_a_whole_game_and_keep_its_secrets() {
    for yaml in [SEVEN, TWO_MODELS] {
        let ended = play(yaml, &[]).await;
        ended.check_secrets();
        // The village votes for Alice, then for Bob, while the werewolves
        // eat from the end of the alphabet.
        let deaths: Vec<String> = ended
            .facts("death")
            .iter()
            .map(|d| d["player"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(deaths, ["Grace", "Alice", "Frank", "Bob"]);
        assert_eq!(ended.facts("outcome")[0]["won"], "villagers");
        // Night woke the villagers too, who have nothing then but to think.
        let first = &ended.shown["Eve"][0];
        assert!(first.contains("Night 1 falls."));
        assert!(first.contains("name: \"think\"") && first.contains("name: \"wait\""));
        assert!(!first.contains("name: \"speak\"") && !first.contains("name: \"vote\""));
        // The dead are left alone.
        let calls = &ended.shown["Grace"];
        assert!(calls.len() <= 2, "Grace was called {} times", calls.len());
    }
}

#[tokio::test(start_paused = true)]
async fn what_a_werewolf_drafted_at_night_does_not_reach_the_village_by_day() {
    // Bob's first call, begun at nightfall, ends once the two minutes of
    // the night are over.
    let ended = play(SEVEN, &[(0, 130)]).await;
    ended.check_secrets();
    let late = ended.events.iter().find_map(|event| match event {
        Event::Send { message, .. } if message.from == "Bob" => Some(message),
        _ => None,
    });
    let late = late.unwrap();
    assert!(
        matches!(Act::read(&late.payload), Some(Act::Speak { text, .. }) if text.contains(HOWL)),
        "Bob did say it: {}",
        label(late)
    );
    let dropped = ended.facts("dropped");
    assert_eq!(dropped[0]["message"], json!(late.id));
    assert_eq!(dropped[0]["why"], "discussion pack-1 is not open");
    // And his model is told so.
    let shown = ended.shown["Bob"].last().unwrap();
    assert!(shown.contains("You spoke too late, and nobody heard you"));
}

#[test]
fn a_role_can_have_its_own_model_and_its_players_their_own_prompts() {
    let config = Config::from_yaml(TWO_MODELS).unwrap();
    let deal = Players::new(&config).unwrap().give(&ROLES).unwrap();
    let config = config.with_deal(&deal.logged()).unwrap();
    let setting = |name: &str, key: &str| config.settings(name).unwrap()[key].clone();
    assert_eq!(setting("Alice", "model")["model"], "claude-sonnet-5-6");
    assert_eq!(setting("Eve", "model")["model"], "claude-haiku-5-5");
    assert_eq!(setting("Alice", "prompt")[3], "bold");
    assert_eq!(setting("Bob", "prompt")[3], "quiet");
}

#[test]
fn the_prompts_name_nobody() {
    for yaml in [SEVEN, TWO_MODELS] {
        let config = Config::from_yaml(yaml).unwrap();
        for (prompt, text) in config.prompts.iter().chain(&config.game_rules) {
            let mut words = text.split(|c: char| !c.is_alphabetic());
            assert_eq!(words.find(|word| NAMES.contains(word)), None, "{prompt}");
        }
    }
}
