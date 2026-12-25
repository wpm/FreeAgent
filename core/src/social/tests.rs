//! Tables run by a scripted game, with scripted players, on a paused
//! clock.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::*;
use crate::llm::{Chat, ChatError, Kind, Reply, Request, ToolCall, ToolSpec, Turn, label};
use crate::{Actor, ActorSpec, Config, Context, Episode, Event, Message, to};

/// What a test's game does at a time, or on hearing something.
type Play = dyn Fn(&mut Table, &Context) -> anyhow::Result<()>;
type React = dyn Fn(&mut Table, &Heard, &Context) -> anyhow::Result<()>;

/// A game that plays by a script: each of `plays` at its second, and
/// `react` to whatever the table hears.
struct Game {
    table: RefCell<Table>,
    plays: Vec<(u64, Box<Play>)>,
    react: Box<React>,
    heard: Rc<RefCell<Vec<(u64, Heard)>>>,
    began: tokio::time::Instant,
}

#[async_trait(?Send)]
impl Actor for Game {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        let mut table = self.table.borrow_mut();
        let heard = table.handle(&message, ctx)?;
        if heard != Heard::Other {
            (self.react)(&mut table, &heard, ctx)?;
            let at = self.began.elapsed().as_secs();
            self.heard.borrow_mut().push((at, heard));
        } else if message.payload == "start" {
            for (i, (at, _)) in self.plays.iter().enumerate() {
                ctx.think_after(Duration::from_secs(*at), json!({ "play": i }))?;
            }
        } else if let Some(i) = message.payload["play"].as_u64() {
            (self.plays[usize::try_from(i)?].1)(&mut table, ctx)?;
        }
        table.send(ctx)
    }
}

/// A player that does each act of its script at its second, whether or not
/// it may, and remembers what it is told.
struct Player {
    told: Rc<RefCell<BTreeMap<String, Vec<Told>>>>,
}

#[async_trait(?Send)]
impl Actor for Player {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        if !message.is_thought() {
            let told = Told::read(&message.payload).unwrap();
            let mut all = self.told.borrow_mut();
            all.entry(ctx.name().to_owned()).or_default().push(told);
        } else if let Some(at) = message.payload["at"].as_u64() {
            let act = json!({ "act": message.payload["act"] });
            ctx.think_after(Duration::from_secs(at), act)?;
        } else {
            ctx.send(to("game"), message.payload["act"].clone())?;
        }
        Ok(())
    }
}

/// What happened in a finished run.
struct Ran {
    /// What the table heard, and the second it heard it.
    heard: Vec<(u64, Heard)>,
    told: BTreeMap<String, Vec<Told>>,
    events: Vec<Event>,
}

impl Ran {
    /// The ballots that closed, with when, and how.
    fn closed(&self) -> Vec<(u64, Closed)> {
        self.heard
            .iter()
            .filter_map(|(at, heard)| match heard {
                Heard::BallotClosed(closed) => Some((*at, closed.clone())),
                _ => None,
            })
            .collect()
    }

    /// Everything `player` was told, in words.
    fn words(&self, player: &str) -> Vec<String> {
        self.told
            .get(player)
            .into_iter()
            .flatten()
            .map(|told| match &told.speaker {
                Some(speaker) => format!("{speaker}: {}", told.words()),
                None => told.words(),
            })
            .collect()
    }

    /// Why each message that was dropped was.
    fn dropped(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Log { data, .. } => {
                    Some(data.get("dropped")?["why"].as_str().unwrap().to_owned())
                }
                _ => None,
            })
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

fn names(names: &str) -> BTreeSet<String> {
    names.split_whitespace().map(str::to_owned).collect()
}

fn at(
    second: u64,
    play: impl Fn(&mut Table, &Context) -> anyhow::Result<()> + 'static,
) -> (u64, Box<Play>) {
    (second, Box::new(play))
}

fn says(second: u64, id: &str, text: &str) -> (u64, Act) {
    (
        second,
        Act::Speak {
            discussion: id.into(),
            text: text.into(),
        },
    )
}

/// A vote for every option in `choice`, or with none, the vote taken back.
fn votes(second: u64, id: &str, choice: &str) -> (u64, Act) {
    let choice = names(choice);
    (
        second,
        Act::Vote {
            ballot: id.into(),
            choice: (!choice.is_empty()).then_some(choice),
        },
    )
}

/// Runs a game of `plays` for an hour, with players who act as `players`
/// say.
async fn run_with(
    players: &[(&str, Vec<(u64, Act)>)],
    plays: Vec<(u64, Box<Play>)>,
    react: impl Fn(&mut Table, &Heard, &Context) -> anyhow::Result<()> + 'static,
) -> Ran {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let told = Rc::new(RefCell::new(BTreeMap::new()));
    let log = Log::default();
    let mut episode = Episode::new(log.clone());
    let game = Game {
        table: RefCell::new(Table::new(
            players.iter().map(|(name, _)| (*name).to_owned()).collect(),
        )),
        plays,
        react: Box::new(react),
        heard: heard.clone(),
        began: tokio::time::Instant::now(),
    };
    episode
        .add("game", Box::new(game), vec![json!("start")])
        .unwrap();
    for (name, acts) in players {
        let thoughts = acts
            .iter()
            .map(|(at, act)| json!({ "at": at, "act": act }))
            .collect();
        let player = Player { told: told.clone() };
        episode.add(*name, Box::new(player), thoughts).unwrap();
    }
    episode
        .start(tokio::time::sleep(Duration::from_secs(3600)))
        .await
        .unwrap();
    let events = std::str::from_utf8(&log.0.borrow())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    Ran {
        heard: heard.take(),
        told: told.take(),
        events,
    }
}

async fn run(players: &[(&str, Vec<(u64, Act)>)], plays: Vec<(u64, Box<Play>)>) -> Ran {
    run_with(players, plays, |_, _, _| Ok(())).await
}

/// Opens `ballot` at the start, changed by `change`: everyone at the table
/// votes for anyone at it, and sees each vote as it is cast.
fn leader(change: impl Fn(&mut Ballot) + 'static) -> Vec<(u64, Box<Play>)> {
    vec![at(0, move |table, ctx| {
        let everyone = table.everyone().clone();
        let voters = everyone
            .iter()
            .map(|voter| (voter.clone(), Options::one_of(everyone.clone())))
            .collect();
        let reveal = Reveal::votes_as_cast(everyone);
        let mut ballot = Ballot::new("leader", "Who leads?", voters, reveal);
        change(&mut ballot);
        table.ballot(ballot, ctx)?;
        Ok(())
    })]
}

fn won(option: &str) -> Option<Decision> {
    Some(Decision::For(names(option)))
}

#[tokio::test(start_paused = true)]
async fn a_majority_that_holds_closes_the_ballot_when_it_has_settled() {
    let ran = run(
        &[
            ("Alice", vec![votes(5, "leader-1", "Carol")]),
            ("Bob", vec![votes(10, "leader-1", "Carol")]),
            ("Carol", vec![votes(15, "leader-1", "Alice")]),
        ],
        leader(|_| ()),
    )
    .await;
    let [(30, closed)] = &ran.closed()[..] else {
        panic!("{:?}", ran.closed());
    };
    assert_eq!(closed.decision, won("Carol"));
    assert_eq!(closed.winner(), Some(&names("Carol")));
    assert_eq!(closed.how, How::Decided);
    assert_eq!(closed.votes.len(), 3, "a vote after the decision counts");
    assert_eq!(
        ran.words("Carol"),
        [
            "Who leads?",
            "Alice votes for Carol. Carol 1.",
            "Bob votes for Carol. Carol 2. That decides the vote, which closes in 20s unless it changes.",
            "leader-1 has closed.",
        ]
    );
    // Alice is not told of her own vote.
    assert_eq!(ran.words("Alice").len(), 4);
}

#[tokio::test(start_paused = true)]
async fn switching_and_withdrawing_break_a_majority_and_start_the_time_again() {
    let ran = run(
        &[
            (
                "Alice",
                vec![
                    votes(0, "leader-1", "Carol"),
                    // Taken back 15 seconds after the majority, and cast
                    // again: the 20 seconds start again.
                    votes(20, "leader-1", ""),
                    votes(22, "leader-1", "Carol"),
                ],
            ),
            (
                "Bob",
                vec![
                    votes(5, "leader-1", "Carol"),
                    // The majority moves to Alice.
                    votes(30, "leader-1", "Alice"),
                ],
            ),
            ("Carol", vec![votes(6, "leader-1", "Alice")]),
        ],
        leader(|_| ()),
    )
    .await;
    let [(50, closed)] = &ran.closed()[..] else {
        panic!("{:?}", ran.closed());
    };
    assert_eq!(closed.decision, won("Alice"));
    let words = ran.words("Carol");
    assert!(
        words.contains(&"Alice takes their vote back. Alice 1, Carol 1.".to_owned()),
        "{words:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn at_the_limit_a_leader_wins_and_a_tie_decides_nothing() {
    let limited = || leader(|ballot| ballot.limit = Some(Duration::from_secs(60)));
    let four = async |last: &str| {
        run_with(
            &[
                ("Alice", vec![votes(1, "leader-1", "Bob")]),
                ("Bob", vec![votes(1, "leader-1", "Alice")]),
                ("Carol", vec![votes(50, "leader-1", last)]),
                ("Dave", vec![]),
            ],
            limited(),
            |_, _, _| Ok(()),
        )
        .await
    };
    let ran = four("Bob").await;
    let [(60, closed)] = &ran.closed()[..] else {
        panic!("{:?}", ran.closed());
    };
    assert_eq!(closed.decision, won("Bob"));
    assert_eq!(closed.how, How::Limit);
    assert!(!closed.votes.contains_key("Dave"), "Dave missed it");

    let ran = four("Carol").await;
    let [(60, closed)] = &ran.closed()[..] else {
        panic!("{:?}", ran.closed());
    };
    assert_eq!(closed.decision, None);
    assert_eq!(most(&closed.votes).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_limit_that_comes_after_the_close_is_ignored() {
    let ran = run(
        &[("Alice", vec![votes(1, "leader-1", "Alice")])],
        leader(|ballot| {
            ballot.settle = Duration::ZERO;
            ballot.limit = Some(Duration::from_secs(60));
        }),
    )
    .await;
    assert_eq!(ran.closed().len(), 1);
    assert_eq!(ran.heard.last(), Some(&(60, Heard::Nothing)));
}

#[tokio::test(start_paused = true)]
async fn votes_that_may_not_be_cast_are_dropped_and_logged() {
    let ran = run(
        &[
            (
                "Alice",
                vec![
                    votes(1, "leader-1", "nobody"),
                    votes(2, "leader-1", "Alice Bob"),
                    votes(3, "leader-1", "Alice"),
                    votes(4, "leader-1", "Bob"),
                    votes(5, "leader-7", "Bob"),
                    votes(70, "leader-1", "Bob"),
                ],
            ),
            ("Bob", vec![says(6, "talk-1", "Hello?")]),
        ],
        leader(|ballot| {
            ballot.changes = false;
            ballot.limit = Some(Duration::from_secs(60));
        }),
    )
    .await;
    assert_eq!(
        ran.dropped(),
        [
            "Alice may not vote so in leader-1",
            "Alice may not vote so in leader-1",
            "Alice has voted in leader-1",
            "ballot leader-7 is not open",
            "discussion talk-1 is not open",
            "ballot leader-1 is not open",
        ]
    );
    assert_eq!(ran.closed()[0].1.votes["Alice"], names("Alice"));
}

#[tokio::test(start_paused = true)]
async fn each_kind_of_reveal_shows_what_it_says_to_whom_it_says() {
    let ballot = async |reveal: fn() -> Reveal| {
        run_with(
            &[
                ("Alice", vec![votes(1, "leader-1", "Bob")]),
                ("Bob", vec![votes(2, "leader-1", "Bob")]),
                ("Carol", vec![]),
            ],
            leader(move |ballot| ballot.reveal = reveal()),
            |_, _, _| Ok(()),
        )
        .await
    };
    let closed = "leader-1 has closed.";

    let ran = ballot(|| Reveal::Never).await;
    assert_eq!(ran.words("Carol"), ["Who leads?", closed]);

    let ran = ballot(|| Reveal::votes_as_cast(names("Alice Bob"))).await;
    assert_eq!(ran.words("Carol"), ["Who leads?", closed]);
    assert_eq!(
        ran.told["Bob"][1],
        Told {
            private: "Alice votes for Bob. Bob 1.".into(),
            changes: vec![Change::Voted {
                ballot: "leader-1".into(),
                vote: Some(Vote {
                    voter: "Alice".into(),
                    choice: Some(names("Bob"))
                }),
                count: vec![Counted {
                    choice: names("Bob"),
                    votes: 1
                }],
            }],
            ..Told::default()
        }
    );

    let ran = ballot(|| Reveal::AsCast {
        to: names("Carol"),
        what: What::Counts,
    })
    .await;
    let words = ran.words("Carol");
    assert_eq!(words[1], "The votes have changed. Bob 1.");
    assert!(!format!("{:?}", ran.told["Carol"][1]).contains("Alice"));
    assert_eq!(ran.words("Alice"), ["Who leads?", closed]);

    let ran = ballot(|| Reveal::votes_at_close(names("Alice Bob Carol"))).await;
    assert_eq!(
        ran.words("Carol"),
        [
            "Who leads?",
            "The vote is over. Alice voted for Bob; Bob voted for Bob."
        ]
    );
    assert!(ran.told["Carol"][1].private.is_empty(), "everyone sees it");

    let ran = ballot(|| Reveal::counts_at_close(names("Carol"))).await;
    assert_eq!(ran.words("Alice"), ["Who leads?", closed]);
    assert_eq!(ran.words("Carol")[1], "The vote is over. Bob 2.");
    assert!(!ran.told["Carol"][1].private.is_empty());
}

#[tokio::test(start_paused = true)]
async fn discussions_overlap_each_with_its_own_speakers_and_listeners() {
    let ran = run(
        &[
            (
                "Alice",
                vec![
                    says(1, "everyone-1", "Hello."),
                    says(2, "pair-2", "Psst."),
                    says(12, "pair-2", "Too late."),
                    says(20, "everyone-1", "The dead talk."),
                ],
            ),
            (
                "Bob",
                vec![
                    says(3, "pair-2", "Yes?"),
                    says(13, "everyone-1", "Still here."),
                ],
            ),
            ("Carol", vec![says(4, "pair-2", "Who's there?")]),
        ],
        vec![
            at(0, |table, ctx| {
                let everyone = table.everyone().clone();
                table.discuss(Discussion::among("everyone", everyone), ctx)?;
                let mut pair = Discussion::among("pair", names("Alice Bob"));
                pair.limit = Some(Duration::from_secs(10));
                table.discuss(pair, ctx)?;
                table.announce("Talk.");
                Ok(())
            }),
            at(15, |table, ctx| {
                table.set_speakers("everyone-1", names("Bob Carol"), ctx)
            }),
        ],
    )
    .await;
    assert_eq!(
        ran.words("Carol"),
        ["Talk.", "Alice: Hello.", "Bob: Still here."]
    );
    assert_eq!(
        ran.words("Bob"),
        [
            "Talk.",
            "Alice: Hello.",
            "Alice: Psst.",
            "pair-2 has closed."
        ]
    );
    assert_eq!(
        ran.words("Alice"),
        [
            "Talk.",
            "Bob: Yes?",
            "pair-2 has closed.",
            "Bob: Still here.",
            "everyone-1 has closed."
        ]
    );
    // While two are open, a line says which it is from.
    assert_eq!(ran.told["Bob"][2].discussion.as_deref(), Some("pair-2"));
    assert_eq!(ran.told["Carol"][2].discussion, None);
    assert_eq!(
        ran.dropped(),
        [
            "Carol may not speak in pair-2",
            "discussion pair-2 is not open",
            "Alice may not speak in everyone-1",
        ]
    );
    assert!(
        ran.heard
            .contains(&(10, Heard::DiscussionClosed("pair-2".into())))
    );
}

#[tokio::test(start_paused = true)]
async fn what_changes_at_once_reaches_each_player_in_one_message() {
    let ran = run(
        &[("Alice", vec![]), ("Bob", vec![]), ("Carol", vec![])],
        vec![
            at(0, |table, ctx| {
                table.announce("Night falls.");
                table.whisper("Carol", "You see in the dark.");
                table.discuss(Discussion::among("wolves", names("Alice Bob")), ctx)?;
                for wolf in ["Alice", "Bob"] {
                    table.whisper(wolf, "Whom?");
                }
                let voters = names("Alice Bob")
                    .into_iter()
                    .map(|wolf| (wolf, Options::one_of(["Carol"])))
                    .collect();
                table.ballot(Ballot::new("hunt", "Whom?", voters, Reveal::Never), ctx)?;
                Ok(())
            }),
            at(1, |table, _| {
                table.remove("Carol");
                table.announce("Day breaks.");
                Ok(())
            }),
        ],
    )
    .await;
    assert_eq!(ran.words("Alice"), ["Night falls.\nWhom?", "Day breaks."]);
    assert_eq!(ran.told["Alice"], ran.told["Bob"]);
    assert_eq!(ran.told["Alice"][0].changes.len(), 2);
    assert_eq!(
        ran.words("Carol"),
        ["Night falls.\nYou see in the dark."],
        "and nothing once removed"
    );
}

#[tokio::test(start_paused = true)]
async fn a_table_refuses_what_makes_no_sense() {
    let ran = run(
        &[("Alice", vec![]), ("Bob", vec![])],
        vec![at(0, |table, ctx| {
            let one = |name: &str, options| BTreeMap::from([(name.to_owned(), options)]);
            let mut refused = |voters, reveal| {
                let ballot = Ballot::new("b", "?", voters, reveal);
                format!("{:#}", table.ballot(ballot, ctx).unwrap_err())
            };
            let yes = || Options::one_of(["yes"]);
            assert!(refused(BTreeMap::new(), Reveal::Never).contains("no voters"));
            assert!(refused(one("Zed", yes()), Reveal::Never).contains("\"Zed\""));
            assert!(
                refused(one("Bob", yes()), Reveal::votes_as_cast(names("Zed"))).contains("\"Zed\"")
            );
            let two = Options::some_of(2, ["yes"]);
            assert!(refused(one("Bob", two), Reveal::Never).contains("2 of 1"));
            let zed = Discussion::among("d", names("Zed"));
            assert!(table.discuss(zed, ctx).is_err());
            assert!(table.set_speakers("d-1", names("Bob"), ctx).is_err());
            assert!(table.close_ballot("b-1", ctx).is_none());
            Ok(())
        })],
    )
    .await;
    assert!(ran.told.is_empty());
}

/// Avalon's four moves, one after another, while a discussion with no time
/// limit goes on from start to end.
#[tokio::test(start_paused = true)]
async fn avalons_moves_are_ballots_and_its_talk_never_stops() {
    let one = |id: &str, choice: &str, second| vec![votes(second, id, choice)];
    let mut alice = one("propose-2", "Alice Bob", 1);
    alice.extend(one("approve-3", "approve", 2));
    alice.extend(one("quest-4", "support", 6));
    let mut bob = one("approve-3", "approve", 3);
    bob.extend(one("quest-4", "sabotage", 7));
    bob.extend(one("merlin-5", "Carol", 9));
    bob.push(says(5, "table-1", "I will not fail you."));
    let mut carol = one("approve-3", "reject", 4);
    carol.push(says(8, "table-1", "One of you did."));

    fn vote_on(
        table: &mut Table,
        ctx: &Context,
        name: &str,
        voters: Vec<(String, Options)>,
        reveal: fn(BTreeSet<String>) -> Reveal,
        decided: Decided,
    ) -> anyhow::Result<()> {
        let mut ballot = Ballot::new(
            name,
            format!("{name}?"),
            voters.into_iter().collect(),
            reveal(table.everyone().clone()),
        );
        ballot.decided = decided;
        ballot.settle = Duration::ZERO;
        table.ballot(ballot, ctx)?;
        Ok(())
    }

    let ran = run_with(
        &[("Alice", alice), ("Bob", bob), ("Carol", carol)],
        vec![at(0, |table, ctx| {
            let everyone = table.everyone().clone();
            table.discuss(Discussion::among("table", everyone.clone()), ctx)?;
            let team = vec![("Alice".into(), Options::some_of(2, everyone))];
            let decided = Box::new(all_agree);
            vote_on(table, ctx, "propose", team, Reveal::votes_at_close, decided)
        })],
        |table, heard, ctx| {
            let Heard::BallotClosed(closed) = heard else {
                return Ok(());
            };
            let everyone = table.everyone().clone();
            match closed.id.as_str() {
                "propose-2" => {
                    assert_eq!(closed.winner(), Some(&names("Alice Bob")));
                    let voters = everyone
                        .into_iter()
                        .map(|p| (p, Options::one_of(["approve", "reject"])))
                        .collect();
                    let decided = Box::new(everyone_voted);
                    vote_on(
                        table,
                        ctx,
                        "approve",
                        voters,
                        Reveal::votes_at_close,
                        decided,
                    )
                }
                "approve-3" => {
                    let approved = count(&closed.votes)
                        .iter()
                        .any(|c| c.choice == names("approve") && c.votes * 2 > everyone.len());
                    assert!(approved);
                    let voters = vec![
                        ("Alice".into(), Options::one_of(["support"])),
                        ("Bob".into(), Options::one_of(["support", "sabotage"])),
                    ];
                    let decided = Box::new(everyone_voted);
                    vote_on(
                        table,
                        ctx,
                        "quest",
                        voters,
                        Reveal::counts_at_close,
                        decided,
                    )
                }
                "quest-4" => {
                    let voters = vec![("Bob".into(), Options::one_of(["Alice", "Carol"]))];
                    let decided = Box::new(all_agree);
                    vote_on(
                        table,
                        ctx,
                        "merlin",
                        voters,
                        Reveal::votes_at_close,
                        decided,
                    )
                }
                _ => {
                    assert!(table.is_open("table-1"));
                    ctx.stop();
                    Ok(())
                }
            }
        },
    )
    .await;
    let closed = ran.closed();
    let ids: Vec<(u64, &str)> = closed.iter().map(|(at, c)| (*at, c.id.as_str())).collect();
    assert_eq!(
        ids,
        [
            (1, "propose-2"),
            (4, "approve-3"),
            (7, "quest-4"),
            (9, "merlin-5")
        ]
    );
    assert_eq!(
        ran.words("Carol"),
        [
            "You may now speak in table-1.",
            "The vote is over. Alice voted for Alice, Bob.",
            "The vote is over. Alice voted for approve; Bob voted for approve; Carol voted for reject.",
            "Bob: I will not fail you.",
            "The vote is over. sabotage 1, support 1.",
        ]
    );
    // Who sabotaged the quest is nowhere in what Carol was told.
    assert!(!ran.words("Carol")[4].contains("Bob"));
}

/// A reply: after how many seconds, the tool called, and with what.
type Step = (u64, &'static str, Value);

/// The tools and the transcript a model was shown.
type Asked = (Vec<ToolSpec>, Vec<Turn>);

/// A model that replies from a script, each reply after a number of
/// seconds, and then waits for ever.
#[derive(Clone, Default)]
struct Scripted {
    replies: Rc<RefCell<Vec<Step>>>,
    asked: Rc<RefCell<Vec<Asked>>>,
}

#[async_trait(?Send)]
impl Chat for Scripted {
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError> {
        let n = self.asked.borrow().len();
        self.asked
            .borrow_mut()
            .push((request.tools.to_vec(), request.turns.to_vec()));
        let (delay, name, arguments) =
            self.replies
                .borrow()
                .get(n)
                .cloned()
                .unwrap_or((0, "wait", json!({})));
        tokio::time::sleep(Duration::from_secs(delay)).await;
        Ok(Reply {
            tool_calls: vec![ToolCall {
                id: format!("c{n}"),
                name: name.into(),
                arguments,
            }],
            ..Reply::default()
        })
    }
}

/// Runs `plays` with one `llm` player, Alice, whose model is `model`, and
/// Bob, who acts by script. Gives what Bob was told, and the log's events.
async fn run_model(
    model: &Scripted,
    bob: &[(u64, Act)],
    plays: Vec<(u64, Box<Play>)>,
) -> (Vec<Told>, Vec<Event>) {
    let config = Config::from_yaml(
        "actors:
  game: { kind: game, thoughts: [start] }
  Alice: { kind: llm, tools: [speak, vote, wait], reconsider: false,
           model: { endpoint: { base_url: http://localhost/v1 }, model: m } }
  Bob: { kind: player }",
    )
    .unwrap();
    let mut config = config;
    config.actors["Bob"].thoughts = bob
        .iter()
        .map(|(at, act)| json!({ "at": at, "act": act }))
        .collect();
    let plays = RefCell::new(Some(plays));
    let told = Rc::new(RefCell::new(BTreeMap::new()));
    let log = Log::default();
    let build = |spec: &ActorSpec| -> anyhow::Result<Box<dyn Actor>> {
        match spec.kind {
            "game" => Ok(Box::new(Game {
                table: RefCell::new(Table::new(names("Alice Bob"))),
                plays: plays.take().unwrap(),
                react: Box::new(|_, _, _| Ok(())),
                heard: Rc::default(),
                began: tokio::time::Instant::now(),
            })),
            "player" => Ok(Box::new(Player { told: told.clone() })),
            _ => Kind::new().build_with(spec, Box::new(model.clone())),
        }
    };
    Episode::from_config(&config, build, log.clone())
        .unwrap()
        .start(tokio::time::sleep(Duration::from_secs(3600)))
        .await
        .unwrap();
    let events = std::str::from_utf8(&log.0.borrow())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (told.take().remove("Bob").unwrap_or_default(), events)
}

fn tool_names(tools: &[ToolSpec]) -> Vec<&str> {
    tools.iter().map(|t| t.name.as_str()).collect()
}

/// What the model's tool calls returned, in order.
fn results(turns: &[Turn]) -> Vec<&str> {
    turns
        .iter()
        .filter_map(|turn| match turn {
            Turn::Tool { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_model_speaks_and_votes_only_while_it_may() {
    let model = Scripted::default();
    *model.replies.borrow_mut() = vec![
        (1, "wait", json!({})),
        (1, "speak", json!({ "text": "I like Bob." })),
        (1, "vote", json!({ "choice": "Bob" })),
        (1, "vote", json!({ "withdraw": true })),
        (1, "vote", json!({ "choice": "Zed" })),
    ];
    let bob = [
        says(12, "talk-1", "And I you."),
        says(14, "talk-1", "Vote!"),
        says(16, "talk-1", "Why did you?"),
        votes(30, "leader-2", "Alice"),
    ];
    let mut plays = vec![
        at(0, |table, _| {
            table.announce("Welcome.");
            Ok(())
        }),
        at(60, |table, ctx| {
            table.close_discussion("talk-1", ctx);
            table.close_ballot("leader-2", ctx);
            table.announce("Goodbye.");
            Ok(())
        }),
    ];
    plays.push(at(10, |table, ctx| {
        let everyone = table.everyone().clone();
        table.discuss(Discussion::among("talk", everyone), ctx)?;
        (leader(|_| ())[0].1)(table, ctx)
    }));
    let (told, _) = run_model(&model, &bob, plays).await;

    let asked = model.asked.borrow();
    let offered: Vec<Vec<&str>> = asked.iter().map(|(tools, _)| tool_names(tools)).collect();
    assert_eq!(offered[0], ["wait"]);
    assert_eq!(offered[1], ["speak", "vote", "wait"]);
    assert_eq!(offered.last().unwrap(), &["wait"]);

    // Its vote's schema: its options, and once it has voted, a way back.
    let vote = |call: usize| &asked[call].0[1];
    assert_eq!(
        vote(1).parameters["properties"]["choice"]["enum"],
        json!(["Alice", "Bob"])
    );
    assert!(vote(1).description.ends_with("Who leads?"));
    assert_eq!(vote(1).parameters["required"], json!(["choice"]));
    assert!(vote(1).parameters["properties"].get("withdraw").is_none());
    assert!(vote(3).description.ends_with("Your vote now is for Bob."));
    assert!(vote(3).parameters["properties"].get("withdraw").is_some());

    let (_, turns) = asked.last().unwrap();
    assert_eq!(
        results(turns)[..5],
        [
            "Waiting.",
            "Said.",
            "You voted for Bob.",
            "You took your vote back.",
            "You did not vote: \"choice\" must be 1 of Alice, Bob.",
        ]
    );
    // A relayed line is its speaker's.
    assert!(turns.iter().any(
        |t| matches!(t, Turn::User { content } if content.starts_with("[Bob, game/") && content.ends_with("] And I you."))
    ));
    let words: Vec<String> = told.iter().map(Told::words).collect();
    assert_eq!(words[2], "I like Bob.");
    assert_eq!(told[2].speaker.as_deref(), Some("Alice"));
    assert_eq!(words[3], "Alice votes for Bob. Bob 1.");
}

#[tokio::test(start_paused = true)]
async fn what_a_model_drafted_for_something_closed_reaches_nobody() {
    let model = Scripted::default();
    // Both calls begin at 0 and 10 while one discussion or ballot is open,
    // and end once the next has opened in its place.
    *model.replies.borrow_mut() = vec![
        (5, "speak", json!({ "text": "Let us eat Bob." })),
        (0, "wait", json!({})),
        (5, "vote", json!({ "choice": "Bob" })),
    ];
    let night_then_day = |name: &'static str| {
        move |table: &mut Table, ctx: &Context| {
            table.close_discussion("night-1", ctx);
            table.announce(name);
            let everyone = table.everyone().clone();
            let alone = names("Alice");
            table.discuss(
                Discussion::among(name, if name == "night" { alone } else { everyone }),
                ctx,
            )?;
            Ok(())
        }
    };
    let poll = |table: &mut Table, ctx: &Context| (leader(|_| ())[0].1)(table, ctx);
    let plays = vec![
        at(0, night_then_day("night")),
        at(2, night_then_day("day")),
        at(10, poll),
        at(12, move |table, ctx| {
            table.close_ballot("leader-3", ctx);
            poll(table, ctx)
        }),
    ];
    let (told, events) = run_model(&model, &[], plays).await;
    assert!(
        !format!("{told:?}").contains("eat"),
        "what is drafted at night is not heard by day"
    );
    assert!(!told.iter().any(|t| t.words().contains("votes for")));
    let dropped: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            Event::Log { data, .. } => data.get("dropped")?["why"].as_str(),
            _ => None,
        })
        .collect();
    assert_eq!(
        dropped,
        [
            "discussion night-1 is not open",
            "ballot leader-3 is not open"
        ]
    );
    let asked = model.asked.borrow();
    let results = results(&asked.last().unwrap().1);
    assert!(results[0].starts_with("You spoke too late"), "{results:?}");
    assert!(results[2].starts_with("You were too late"), "{results:?}");
}

#[tokio::test(start_paused = true)]
async fn with_several_open_a_model_says_which() {
    let model = Scripted::default();
    *model.replies.borrow_mut() = vec![
        (1, "speak", json!({ "text": "Hm.", "discussion": "b-2" })),
        (1, "wait", json!({})),
    ];
    let plays = vec![at(0, |table, ctx| {
        for name in ["a", "b"] {
            let everyone = table.everyone().clone();
            table.discuss(Discussion::among(name, everyone), ctx)?;
        }
        let voters = |options| BTreeMap::from([("Alice".to_owned(), options)]);
        let team = voters(Options::some_of(2, ["Alice", "Bob"]));
        table.ballot(Ballot::new("team", "Who goes?", team, Reveal::Never), ctx)?;
        let answer = voters(Options::one_of(["approve", "reject"]));
        table.ballot(Ballot::new("team", "Agreed?", answer, Reveal::Never), ctx)?;
        Ok(())
    })];
    let (told, _) = run_model(&model, &[], plays).await;
    let asked = model.asked.borrow();
    let tools = &asked[0].0;
    assert_eq!(
        tools[0].parameters["properties"]["discussion"]["enum"],
        json!(["a-1", "b-2"])
    );
    let vote = &tools[1];
    assert_eq!(
        vote.parameters["properties"]["ballot"]["enum"],
        json!(["team-3", "team-4"])
    );
    assert_eq!(
        vote.parameters["properties"]["choice"]["items"]["enum"],
        json!(["Alice", "Bob", "approve", "reject"])
    );
    assert!(
        vote.description
            .contains("team-4: Agreed? Choose 1 of approve, reject."),
        "{}",
        vote.description
    );
    assert_eq!(told.last().unwrap().discussion.as_deref(), Some("b-2"));
}

#[test]
fn a_relayed_line_is_labelled_with_its_speaker() {
    let labelled = |payload| {
        label(&Message {
            id: "environment/7".into(),
            from: "environment".into(),
            to: to("Alice"),
            payload,
        })
    };
    assert_eq!(
        labelled(json!({ "speaker": "Bob", "text": "Hi." })),
        "[Bob, environment/7] Hi."
    );
    assert_eq!(
        labelled(json!({ "speaker": "Bob", "discussion": "wolves-2", "text": "Hi." })),
        "[Bob in wolves-2, environment/7] Hi."
    );
    assert_eq!(
        labelled(json!({ "text": "Night falls.", "private": "You are the seer." })),
        "[environment, environment/7] Night falls.\nYou are the seer."
    );
    assert_eq!(
        labelled(json!({ "other": 1 })),
        "[environment, environment/7] {\"other\":1}"
    );
}

/// The votes two random players with `seed` cast in ten ballots.
async fn random_votes(seed: &str) -> Vec<Votes> {
    let config = Config::from_yaml(&format!(
        "defaults: {{ {seed} }}
actors:
  game: {{ kind: game, thoughts: [start] }}
  Alice: {{ kind: random }}
  Bob: {{ kind: random }}"
    ))
    .unwrap();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let build = |spec: &ActorSpec| -> anyhow::Result<Box<dyn Actor>> {
        if spec.kind == RANDOM {
            return Random::build(spec);
        }
        Ok(Box::new(Game {
            table: RefCell::new(Table::new(names("Alice Bob"))),
            plays: (0..10)
                .map(|second| {
                    at(second, |table, ctx| {
                        let voters = ["Alice", "Bob"].map(|voter| {
                            (
                                voter.to_owned(),
                                Options::some_of(2, ["1", "2", "3", "4", "5"]),
                            )
                        });
                        let mut ballot = Ballot::new("two", "Which?", voters.into(), Reveal::Never);
                        ballot.decided = Box::new(everyone_voted);
                        ballot.settle = Duration::ZERO;
                        table.ballot(ballot, ctx)?;
                        Ok(())
                    })
                })
                .collect(),
            react: Box::new(|_, _, _| Ok(())),
            heard: heard.clone(),
            began: tokio::time::Instant::now(),
        }))
    };
    Episode::from_config(&config, build, std::io::sink())
        .unwrap()
        .start(tokio::time::sleep(Duration::from_secs(60)))
        .await
        .unwrap();
    heard
        .take()
        .into_iter()
        .filter_map(|(_, heard)| match heard {
            Heard::BallotClosed(closed) => Some(closed.votes),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn random_players_vote_within_their_options_and_a_seed_repeats_them() {
    let votes = random_votes("seed: 7").await;
    assert_eq!(votes.len(), 10);
    assert!(votes.iter().any(|v| v["Alice"] != v["Bob"]));
    assert_eq!(random_votes("seed: 7").await, votes);
    assert_ne!(random_votes("seed: 8").await, votes);
    assert_ne!(random_votes("").await, votes);
}
