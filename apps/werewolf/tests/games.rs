//! Whole games, with players who vote by a script or at random, on a
//! paused clock.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use free_agent::social::{Act, Change, RANDOM, Told};
use free_agent::{Actor, ActorSpec, Config, Context, Deal, Episode, Event, Message, Players, to};
use free_agent_werewolf::Role::{self, Doctor, Seer, Villager, Werewolf};
use free_agent_werewolf::{WEREWOLF, build};
use serde_json::{Value, json};

/// Votes by a script. A line `hunt 1: Carol` has its player vote for Carol
/// in the first hunt it has a vote in; a ballot with no line gets no vote.
struct Scripted {
    script: BTreeMap<String, String>,
    seen: RefCell<BTreeMap<String, u32>>,
    told: Rc<RefCell<BTreeMap<String, Vec<String>>>>,
}

#[async_trait(?Send)]
impl Actor for Scripted {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let told = Told::read(&message.payload).unwrap();
        self.told
            .borrow_mut()
            .entry(ctx.name().to_owned())
            .or_default()
            .push(told.words());
        for change in told.changes {
            let Change::MayVote { ballot, .. } = change else {
                continue;
            };
            let kind = ballot.split('-').next().unwrap().to_owned();
            let time = {
                let mut seen = self.seen.borrow_mut();
                let n = seen.entry(kind.clone()).or_default();
                *n += 1;
                *n
            };
            if let Some(choice) = self.script.get(&format!("{kind} {time}")) {
                let choice = Some(BTreeSet::from([choice.clone()]));
                ctx.send(to(&message.from), Act::Vote { ballot, choice })?;
            }
        }
        Ok(())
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

/// A finished game.
struct Ended {
    /// What each player was told, in words.
    told: BTreeMap<String, Vec<String>>,
    events: Vec<Event>,
}

impl Ended {
    /// What the environment logged under `key`, in order.
    fn facts(&self, key: &str) -> Vec<Value> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Log { data, .. } => data.get(key).cloned(),
                _ => None,
            })
            .collect()
    }

    /// Who died, in order, and how.
    fn deaths(&self) -> Vec<String> {
        self.facts("death")
            .iter()
            .map(|d| {
                let word = |key: &str| d[key].as_str().unwrap().to_owned();
                format!("{} {}", word("player"), word("how"))
            })
            .collect()
    }

    fn won(&self) -> String {
        let outcomes = self.facts("outcome");
        assert_eq!(outcomes.len(), 1);
        outcomes[0]["won"].as_str().unwrap().to_owned()
    }
}

/// A configuration for players with `roles`, all of one `kind`, with every
/// phase limited to a minute.
fn config(roles: &[Role], kind: &str) -> Config {
    let count = |role| roles.iter().filter(|r| **r == role).count();
    Config::from_yaml(&format!(
        "actors:
  environment: {{ kind: werewolf, thoughts: [start], night: 1m, day: 1m, seed: 1 }}
players:
  count: {}
  kind: {kind}
  roles:
    werewolf: {{ count: {} }}
    doctor: {{ count: {} }}
    seer: {{ count: {} }}
    villager:",
        roles.len(),
        count(Werewolf),
        count(Doctor),
        count(Seer),
    ))
    .unwrap()
}

fn deal(config: &Config, roles: &[Role]) -> Deal<Role> {
    Players::new(config).unwrap().give(roles).unwrap()
}

/// Plays `config` with `deal`, whose scripted players vote as `scripts` say.
async fn play_with(
    config: &Config,
    deal: &Deal<Role>,
    scripts: &[(&str, &[(&str, &str)])],
) -> Ended {
    let told = Rc::new(RefCell::new(BTreeMap::new()));
    let log = Log::default();
    let make = |spec: &ActorSpec, deal: &Deal<Role>| -> anyhow::Result<Box<dyn Actor>> {
        if spec.kind != "scripted" {
            return build(spec, deal);
        }
        let script = scripts
            .iter()
            .filter(|(name, _)| *name == spec.name)
            .flat_map(|(_, lines)| *lines)
            .map(|(ballot, choice)| ((*ballot).to_owned(), (*choice).to_owned()))
            .collect();
        Ok(Box::new(Scripted {
            script,
            seen: RefCell::default(),
            told: told.clone(),
        }))
    };
    let ended = Episode::from_deal(config, deal, make, log.clone())
        .unwrap()
        .start(tokio::time::sleep(Duration::from_secs(24 * 3600)))
        .await;
    ended.unwrap();
    let events: Vec<Event> = std::str::from_utf8(&log.0.borrow())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        matches!(events.last(), Some(Event::Stop { by: Some(by) }) if by == "environment"),
        "the game came to its end"
    );
    Ended {
        told: told.take(),
        events,
    }
}

/// Plays a game in which the players, in the order of their names, have
/// `roles`.
async fn play(roles: &[Role], scripts: &[(&str, &[(&str, &str)])]) -> Ended {
    let config = config(roles, "scripted");
    play_with(&config, &deal(&config, roles), scripts).await
}

#[tokio::test(start_paused = true)]
async fn the_village_finds_both_werewolves() {
    let ended = play(
        // Alice, Bob, Carol, Dave, Eve, Frank, Grace
        &[
            Werewolf, Werewolf, Doctor, Seer, Villager, Villager, Villager,
        ],
        &[
            ("Alice", &[("hunt 1", "Eve"), ("banish 1", "Frank")]),
            ("Bob", &[("hunt 1", "Eve"), ("hunt 2", "Frank")]),
            (
                "Carol",
                &[
                    ("protect 1", "Dave"),
                    ("banish 1", "Alice"),
                    ("banish 2", "Bob"),
                ],
            ),
            (
                "Dave",
                &[
                    ("check 1", "Alice"),
                    ("banish 1", "Alice"),
                    ("banish 2", "Bob"),
                ],
            ),
            ("Frank", &[("banish 1", "Alice")]),
            ("Grace", &[("banish 1", "Alice"), ("banish 2", "Bob")]),
        ],
    )
    .await;
    assert_eq!(
        ended.deaths(),
        [
            "Eve killed",
            "Alice banished",
            "Frank killed",
            "Bob banished"
        ]
    );
    assert_eq!(ended.won(), "villagers");
    assert_eq!(
        ended.facts("outcome")[0]["alive"],
        json!(["Carol", "Dave", "Grace"])
    );
    assert_eq!(
        ended.facts("phase"),
        [
            json!({ "night": 1 }),
            json!({ "day": 1 }),
            json!({ "night": 2 }),
            json!({ "day": 2 })
        ]
    );
    assert_eq!(
        ended.facts("status")[..2],
        [
            json!({ "text": "Turn 1 · Night", "ends_in_ms": 60_000 }),
            json!({ "text": "Turn 1 · Day", "ends_in_ms": 60_000 }),
        ]
    );
    let told = &ended.told;
    assert!(told["Alice"][0].starts_with(
        "This is a game of Werewolf. The players are Alice, Bob, Carol, Dave, Eve, Frank and Grace. \
         Among them are 2 werewolves, 1 doctor, 1 seer and 3 villagers.\n\
         Night 1 falls. The night ends in 1m at the latest.\n\
         You are a werewolf. The other werewolf is Bob.\n"
    ), "{}", told["Alice"][0]);
    assert!(told["Carol"][0].contains("You are a doctor."));
    assert_eq!(told["Dave"][1], "Alice is a werewolf.");
    // Eve hears how she died and what comes next, and then nothing.
    assert_eq!(told["Eve"].len(), 2);
    assert_eq!(
        told["Eve"][1],
        "Eve was killed in the night.\n\
         Day 1 begins. Everyone may talk and vote. Whom does the village banish? \
         The day ends in 1m at the latest.\n\
         You are dead, and out of the game."
    );
    let last = ended.events.iter().rev().find_map(|event| match event {
        Event::Send { message, .. } => Told::read(&message.payload),
        _ => None,
    });
    assert_eq!(
        last.unwrap().text,
        "The village banishes Bob.\nThe last werewolf is dead. The villagers win."
    );
}

#[tokio::test(start_paused = true)]
async fn the_werewolves_win_once_they_are_as_many_as_the_rest() {
    let ended = play(
        &[Werewolf, Villager, Villager, Villager],
        &[
            ("Alice", &[("hunt 1", "Bob"), ("banish 1", "Carol")]),
            ("Dave", &[("banish 1", "Carol")]),
        ],
    )
    .await;
    assert_eq!(ended.deaths(), ["Bob killed", "Carol banished"]);
    assert_eq!(ended.won(), "werewolves");
    assert!(ended.told["Alice"][0].contains("You are a werewolf, and the only one."));
    assert!(
        !ended.facts("discussion_opened")[0]["id"]
            .as_str()
            .unwrap()
            .starts_with("pack"),
        "a lone werewolf has nobody to talk to"
    );
}

#[tokio::test(start_paused = true)]
async fn a_doctor_saves_the_victim_and_a_tied_day_banishes_nobody() {
    let ended = play(
        &[Werewolf, Doctor, Villager, Villager, Villager],
        &[
            // Nothing by night 2, so that the game ends by the votes of
            // day 2.
            ("Alice", &[("hunt 1", "Carol"), ("banish 1", "Bob")]),
            (
                "Bob",
                &[
                    ("protect 1", "Carol"),
                    ("banish 1", "Alice"),
                    ("banish 2", "Alice"),
                ],
            ),
            ("Carol", &[("banish 2", "Alice")]),
            ("Dave", &[("banish 2", "Alice")]),
        ],
    )
    .await;
    assert_eq!(ended.deaths(), ["Alice banished"]);
    assert_eq!(ended.told["Bob"][1], "You protect Carol tonight.");
    let carol = ended.told["Carol"].join("\n");
    assert!(carol.contains("Nobody was killed in the night."));
    assert!(carol.contains("The village banishes nobody."));
    assert!(ended.facts("tie").is_empty(), "a day's tie is not broken");
}

#[tokio::test(start_paused = true)]
async fn a_tied_hunt_is_broken_at_random_and_logged() {
    let ended = play(
        &[
            Werewolf, Werewolf, Villager, Villager, Villager, Villager, Villager,
        ],
        &[
            ("Alice", &[("hunt 1", "Carol"), ("hunt 2", "Bob")]),
            (
                "Bob",
                &[("hunt 1", "Dave"), ("hunt 2", "Eve"), ("hunt 3", "Frank")],
            ),
            ("Eve", &[("banish 3", "Alice"), ("banish 2", "Alice")]),
            ("Frank", &[("banish 2", "Alice")]),
            ("Grace", &[("banish 2", "Alice"), ("banish 3", "Bob")]),
        ],
    )
    .await;
    let ties = ended.facts("tie");
    assert_eq!(ties[0]["among"], json!([["Carol"], ["Dave"]]));
    let chosen = ties[0]["chosen"][0].as_str().unwrap();
    assert_eq!(ended.deaths()[0], format!("{chosen} killed"));
    // On the second night one werewolf chose the other.
    assert_eq!(ties[1]["among"], json!([["Bob"], ["Eve"]]));
    assert_eq!(ended.facts("seed"), [json!(1)]);
}

#[tokio::test(start_paused = true)]
async fn a_werewolf_can_be_the_werewolves_victim() {
    let ended = play(
        &[
            Werewolf, Werewolf, Werewolf, Villager, Villager, Villager, Villager,
        ],
        &[
            ("Alice", &[("hunt 1", "Carol")]),
            ("Bob", &[("hunt 1", "Carol")]),
            // By day 1 the village sees both others off.
            ("Dave", &[("banish 1", "Alice"), ("banish 2", "Bob")]),
            ("Eve", &[("banish 1", "Alice"), ("banish 2", "Bob")]),
            ("Frank", &[("banish 1", "Alice"), ("banish 2", "Bob")]),
            ("Grace", &[("banish 1", "Alice"), ("banish 2", "Bob")]),
        ],
    )
    .await;
    assert_eq!(
        ended.deaths(),
        ["Carol killed", "Alice banished", "Bob banished"]
    );
    assert_eq!(ended.won(), "villagers");
}

#[tokio::test(start_paused = true)]
async fn two_seers_each_learn_what_they_chose_and_nobody_else_does() {
    let ended = play(
        &[Seer, Seer, Werewolf, Villager, Villager],
        &[
            ("Alice", &[("check 1", "Carol"), ("banish 1", "Carol")]),
            ("Bob", &[("check 1", "Alice"), ("banish 1", "Carol")]),
            ("Eve", &[("banish 1", "Carol")]),
        ],
    )
    .await;
    assert_eq!(ended.told["Alice"][1], "Carol is a werewolf.");
    assert_eq!(ended.told["Bob"][1], "Alice is not a werewolf.");
    for (name, told) in &ended.told {
        let told = told.join("\n");
        assert_eq!(told.contains("is a werewolf."), name == "Alice", "{name}");
        assert_eq!(told.contains("is not a werewolf"), name == "Bob", "{name}");
    }
    assert_eq!(
        ended.facts("finding"),
        [
            json!({ "seer": "Alice", "player": "Carol", "side": "werewolves" }),
            json!({ "seer": "Bob", "player": "Alice", "side": "villagers" })
        ]
    );
    assert_eq!(ended.won(), "villagers");
}

#[tokio::test(start_paused = true)]
async fn random_players_finish_seeded_games_for_each_side() {
    let roles = [
        Werewolf, Werewolf, Doctor, Seer, Villager, Villager, Villager,
    ];
    let mut winners = BTreeMap::<String, u32>::new();
    let mut first = None;
    for seed in 0..40 {
        let mut config = config(&roles, RANDOM);
        config.defaults.insert("seed".into(), json!(seed));
        config.actors["environment"].settings.shift_remove("seed");
        let ended = play_with(&config, &deal(&config, &roles), &[]).await;
        assert!(ended.facts("dropped").is_empty());
        if seed == 0 {
            // The same seed plays the same game again.
            let again = play_with(&config, &deal(&config, &roles), &[]).await;
            assert_eq!(again.deaths(), ended.deaths());
            first = Some(ended.deaths());
        } else if first.as_ref().is_some_and(|f| *f != ended.deaths()) {
            first = None;
        }
        *winners.entry(ended.won()).or_default() += 1;
    }
    assert!(first.is_none(), "different seeds play different games");
    assert!(
        winners["villagers"] > 0 && winners["werewolves"] > 0,
        "{winners:?}"
    );
}

#[test]
fn a_game_that_cannot_be_played_is_an_error_at_once() {
    let environment = "environment: { kind: werewolf, thoughts: [start] }";
    let players = |roles: &str| {
        format!("actors: {{ {environment} }}\nplayers: {{ count: 4, kind: random, {roles} }}")
    };
    for (yaml, expected) in [
        (players("roles: { villager: }"), "no werewolf"),
        (
            players("roles: { werewolf: { count: 2 }, villager: }"),
            "more other players than werewolves",
        ),
        (players(""), "has no role"),
        (
            players("roles: { witch: { count: 1 }, villager: }"),
            "expected one of `werewolf`, `doctor`, `seer`, `villager`",
        ),
        (format!("actors: {{ {environment} }}"), "no werewolf"),
        (
            players("roles: { werewolf: { count: 1 }, villager: }")
                .replace("thoughts: [start]", ""),
            "nothing begins the game",
        ),
        (
            players("roles: { werewolf: { count: 1 }, villager: }")
                .replace("thoughts", "night: soon, thoughts"),
            "\"environment\"'s settings",
        ),
    ] {
        let config = Config::from_yaml(&yaml).unwrap();
        let Err(error) = free_agent_werewolf::episode(&config, std::io::sink()) else {
            panic!("built {yaml}");
        };
        let error = format!("{error:#}");
        assert!(error.contains(expected), "{yaml}: {error}");
    }
}

#[test]
fn the_example_can_be_played() {
    let config = Config::from_yaml(include_str!("../random.yaml")).unwrap();
    assert_eq!(config.actors["environment"].kind, WEREWOLF);
    free_agent_werewolf::episode(&config, std::io::sink()).unwrap();
}
