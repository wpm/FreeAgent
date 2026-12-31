//! The host's one tool, `classify`, whose code is the game's rules.
//!
//! The host's model classifies every message by id: whether it is
//! addressed to the host, and whether it is a question, a guess or
//! chatter, with the answer and the host's reply. The code does the rest:
//! it checks that every message was classified, numbers the questions,
//! announces them, decides a win by the name, blocks replies that give
//! the name away, and ends the game.
//!
//! A win is the code's to decide. A plain guess of the object's name put
//! to the host wins whatever the model answers, and a guess the model
//! calls right does not win unless it holds the name. A guess that names
//! the object before time runs out still wins if the host's model is only
//! then judging it: the game waits for that, up to [`GRACE`].

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::time::Duration;

use async_trait::async_trait;
use free_agent::llm::{Tool, ToolContext, ToolResult};
use free_agent::{ActorSpec, Message, Status};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::words;

/// How many questions the players have, guesses included.
pub const QUESTIONS: u32 = 20;

/// How long a game may take, unless the host's settings say otherwise.
pub const TIME_LIMIT: Duration = Duration::from_secs(15 * 60);

/// How long past the time limit the host's model has to judge messages
/// that named the object before it.
pub const GRACE: Duration = Duration::from_secs(30);

/// The thought that ends the game when its time is up.
const TIME_UP: &str = "time up";

/// The thought that ends the game when [`GRACE`] has passed too.
const GRACE_OVER: &str = "grace over";

/// The host's settings that `classify` reads.
#[derive(Debug, Serialize, Deserialize)]
struct HostSettings {
    /// The object; the host's model picks one when absent.
    #[serde(default)]
    secret: Option<String>,
    /// How long the game may take.
    #[serde(default = "time_limit", with = "humantime_serde")]
    time_limit: Duration,
    /// How many questions the players have.
    #[serde(default = "questions")]
    questions: u32,
}

fn time_limit() -> Duration {
    TIME_LIMIT
}

fn questions() -> u32 {
    QUESTIONS
}

/// What the host's model says one message is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    /// The message's id, such as `bob/7`.
    pub message: String,
    /// Whether it puts a question or a guess to the host.
    #[serde(default)]
    pub addressed_to_host: bool,
    /// What it is.
    pub kind: Kind,
    /// The truthful answer, for a question or guess to the host. For a
    /// guess, `yes` says it names the object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    /// The host's reply, for a question or guess to the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What a message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A yes-or-no question about the object.
    Question,
    /// A question that names a particular object.
    Guess,
    /// Anything else.
    Chatter,
}

/// A yes-or-no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Yes.
    Yes,
    /// No.
    No,
}

impl Answer {
    fn bare(self) -> &'static str {
        match self {
            Answer::Yes => "Yes.",
            Answer::No => "No.",
        }
    }
}

#[derive(Deserialize)]
struct Arguments {
    classifications: Vec<Classification>,
}

/// The state of the game, all in one place.
#[derive(Default)]
struct Game {
    secret: Option<String>,
    /// Messages heard and not yet classified, in the order they came,
    /// with their text.
    pending: Vec<(String, String)>,
    /// Ids of the messages classified already.
    classified: BTreeSet<String>,
    /// How many questions have been put, guesses included.
    asked: u32,
    /// Whether the time limit has passed. Only the messages still pending
    /// can win then, and nothing more is heard.
    time_up: bool,
    over: bool,
    /// When the time limit passes, once the game has begun.
    ends: Option<Instant>,
}

impl Game {
    /// How the game stands, of `limit` questions.
    fn status(&self, limit: u32) -> Status {
        let left = |ends: Instant| ends.saturating_duration_since(Instant::now());
        let text = format!("{} of {limit} questions used", self.asked);
        Status::new(text, self.ends.map(left))
    }
}

/// The `classify` tool: see the [module](self).
pub struct Classify {
    settings: HostSettings,
    game: RefCell<Game>,
}

/// Makes `classify` for the host `spec` describes.
///
/// # Errors
///
/// When the host's `secret`, `time_limit` or `questions` setting is
/// malformed.
pub fn make(spec: &ActorSpec) -> anyhow::Result<Box<dyn Tool>> {
    let settings: HostSettings = spec.read()?;
    let game = Game {
        secret: settings.secret.clone(),
        ..Game::default()
    };
    Ok(Box::new(Classify {
        settings,
        game: RefCell::new(game),
    }))
}

/// The secret as a model wrote it, tidied: no quotes or final full stop.
fn tidy(secret: &str) -> String {
    let secret = secret
        .trim()
        .trim_matches(|c: char| c == '"' || c == '\'' || c == '*')
        .trim_end_matches('.')
        .trim();
    // "A teapot" reads oddly mid-sentence: "It was a teapot."
    match secret.split_once(' ') {
        Some((article @ ("A" | "An"), rest)) => format!("{} {rest}", article.to_lowercase()),
        _ => secret.to_owned(),
    }
}

impl Classify {
    /// Says `line` to everyone, and logs `announce`, a change in the game
    /// for a front end to show.
    fn say(
        &self,
        tc: &ToolContext<'_>,
        line: &str,
        announce: String,
        more: Value,
    ) -> anyhow::Result<()> {
        tc.context().send(None, line)?;
        let status = self.game.borrow().status(self.settings.questions);
        let mut entry = json!({ "announce": announce, "status": status });
        if let Value::Object(more) = more {
            for (k, v) in more {
                entry[k] = v;
            }
        }
        tc.log(entry);
        Ok(())
    }

    /// Says the last line and stops the run.
    fn end(
        &self,
        tc: &ToolContext<'_>,
        line: &str,
        announce: String,
        outcome: &str,
    ) -> anyhow::Result<()> {
        self.game.borrow_mut().over = true;
        let asked = self.game.borrow().asked;
        self.say(
            tc,
            line,
            announce,
            json!({ "outcome": outcome, "questions": asked }),
        )?;
        tc.context().stop();
        Ok(())
    }

    /// Ends the game for want of time, which wins it for the host.
    fn end_time_up(&self, tc: &ToolContext<'_>) -> anyhow::Result<()> {
        let secret = self.game.borrow().secret.clone().unwrap_or_default();
        self.end(
            tc,
            &format!("Time's up, so I win. It was {secret}."),
            format!("Time's up: the host wins. It was {secret}"),
            "time_up",
        )
    }

    /// Acts on one classification of a message that said `said`.
    fn judge(&self, tc: &ToolContext<'_>, c: &Classification, said: &str) -> anyhow::Result<()> {
        if !c.addressed_to_host || c.kind == Kind::Chatter || self.game.borrow().over {
            return Ok(());
        }
        let secret = self.game.borrow().secret.clone().unwrap_or_default();
        let limit = self.settings.questions;
        let n = {
            let mut game = self.game.borrow_mut();
            game.asked += 1;
            game.asked
        };
        let left = limit.saturating_sub(n);
        let asker = c.message.split('/').next().unwrap_or_default();
        let mut answer = c.answer.unwrap_or(Answer::No);
        let granted = c.kind == Kind::Guess && answer == Answer::Yes;
        let plain = words::guesses(&secret, said);
        if granted || plain {
            if plain || words::names(&secret, said) {
                if !granted {
                    tc.log(json!({ "overruled": c.message, "said": said }));
                }
                let line = format!("Question {n}: Yes! It was {secret}. You got it in {n}.");
                return self.end(
                    tc,
                    &line,
                    format!("{asker} found it with question {n}: {secret}"),
                    "won",
                );
            }
            tc.log(json!({ "disputed": c.message, "said": said }));
            answer = Answer::No;
        }
        let mut text = match &c.text {
            Some(text) if !text.trim().is_empty() => text.trim().to_owned(),
            _ => answer.bare().to_owned(),
        };
        if c.kind == Kind::Guess && c.answer == Some(Answer::Yes) {
            // A disputed win: the model's own reply may say otherwise.
            text = answer.bare().to_owned();
        }
        if words::leaks(&secret, &text) {
            tc.log(json!({ "leak_blocked": text, "message": c.message }));
            text = answer.bare().to_owned();
        }
        let what = if c.kind == Kind::Guess {
            "guess"
        } else {
            "question"
        };
        if n >= limit {
            let line = format!(
                "Question {n}: {text} That was the last question, so I win. It was {secret}."
            );
            return self.end(
                tc,
                &line,
                format!("No questions left: the host wins. It was {secret}"),
                "lost",
            );
        }
        let line = format!("Question {n}: {text} ({left} left)");
        self.say(
            tc,
            &line,
            format!("{asker} used question {n} ({what}); {left} left"),
            json!({ "question": n, "kind": what, "message": c.message }),
        )
    }
}

#[async_trait(?Send)]
impl Tool for Classify {
    fn name(&self) -> &str {
        "classify"
    }

    fn description(&self) -> String {
        "Classify every message you have not yet classified, by its id, and give your answer to each question or guess put to you. Your answers are said for you.".into()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "classifications": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "message": { "type": "string", "description": "The message's id, such as bob/7." },
                            "addressed_to_host": { "type": "boolean", "description": "Whether it puts a question or a guess to you, the host." },
                            "kind": { "type": "string", "enum": ["question", "guess", "chatter"] },
                            "answer": { "type": "string", "enum": ["yes", "no"], "description": "For a question or guess to you: the truthful answer. For a guess, yes only if it names your object." },
                            "text": { "type": "string", "description": "For a question or guess to you: your short reply, such as \"No.\"" }
                        },
                        "required": ["message", "kind"]
                    }
                }
            },
            "required": ["classifications"]
        })
    }

    fn instructions(&self) -> Option<String> {
        let game = self.game.borrow();
        let secret = game.secret.as_ref()?;
        Some(format!(
            "The secret object is {secret}. Never say any word of its name. {} of {} questions have been used.",
            game.asked, self.settings.questions
        ))
    }

    async fn start(&self, tc: &ToolContext<'_>) -> anyhow::Result<()> {
        let from_config = self.game.borrow().secret.is_some();
        if !from_config {
            let answer = tc
                .ask(
                    "Pick one everyday physical object for a game of Twenty Questions: \
                     something most people could name, not too easy. \
                     Reply with its name alone, with \"a\" or \"an\", such as \"a teapot\".",
                )
                .await?;
            self.game.borrow_mut().secret = Some(tidy(&answer));
        }
        let secret = self.game.borrow().secret.clone().unwrap_or_default();
        let limit = self.settings.questions;
        let minutes = humantime::format_duration(self.settings.time_limit);
        let status = {
            let mut game = self.game.borrow_mut();
            game.ends = Some(Instant::now() + self.settings.time_limit);
            game.status(limit)
        };
        // Logged before the host says anything, so a front end shows the
        // object first.
        tc.log(json!({
            "secret": secret,
            "source": if from_config { "config" } else { "model" },
            "announce": format!("The object is {secret}. The game begins: {limit} questions, {minutes}"),
            "status": status,
            "questions_allowed": limit,
            "time_limit_ms": u64::try_from(self.settings.time_limit.as_millis()).unwrap_or(u64::MAX),
        }));
        tc.think_after(self.settings.time_limit, TIME_UP)?;
        tc.context().send(
            None,
            format!(
                "I'm thinking of an object. You have {limit} questions and {minutes} to find it. \
                 Put yes-or-no questions to me, the host; a guess counts as a question."
            ),
        )?;
        Ok(())
    }

    fn heard(&self, message: &Message, _: &ToolContext<'_>) {
        let text = match &message.payload {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let mut game = self.game.borrow_mut();
        if !game.time_up {
            game.pending.push((message.id.clone(), text));
        }
    }

    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        if self.game.borrow().over {
            return Ok(ToolResult::done("The game is over."));
        }
        let arguments: Arguments = match serde_json::from_value(arguments) {
            Ok(arguments) => arguments,
            Err(e) => {
                return Ok(ToolResult::again(format!(
                    "Nothing was recorded: {e}. Try again."
                )));
            }
        };
        for c in &arguments.classifications {
            let said = {
                let mut game = self.game.borrow_mut();
                match game.pending.iter().position(|(id, _)| *id == c.message) {
                    Some(i) => {
                        let (id, said) = game.pending.remove(i);
                        game.classified.insert(id);
                        Some(said)
                    }
                    None => None,
                }
            };
            let Some(said) = said else {
                let reason = if self.game.borrow().classified.contains(&c.message) {
                    "classified already"
                } else if self.game.borrow().time_up {
                    "time is up"
                } else {
                    "no such message"
                };
                tc.log(json!({ "ignored": c, "reason": reason }));
                continue;
            };
            tc.log(json!({ "classification": c }));
            self.judge(tc, c, &said)?;
        }
        let out_of_time = {
            let game = self.game.borrow();
            game.time_up && game.pending.is_empty() && !game.over
        };
        if out_of_time {
            self.end_time_up(tc)?;
        }
        let game = self.game.borrow();
        if game.over {
            return Ok(ToolResult::done("The game is over."));
        }
        if !game.pending.is_empty() {
            let ids: Vec<&str> = game.pending.iter().map(|(id, _)| id.as_str()).collect();
            tc.log(json!({ "unclassified": ids }));
            return Ok(ToolResult::again(format!(
                "Not yet classified: {}. Classify every message.",
                ids.join(", ")
            )));
        }
        Ok(ToolResult::done(format!(
            "Recorded. {} of {} questions used.",
            game.asked, self.settings.questions
        )))
    }

    async fn thought(&self, data: Value, tc: &ToolContext<'_>) -> anyhow::Result<()> {
        if self.game.borrow().over {
            return Ok(());
        }
        if data == GRACE_OVER {
            return self.end_time_up(tc);
        }
        if data == TIME_UP {
            let waiting: Vec<String> = {
                let mut game = self.game.borrow_mut();
                let secret = game.secret.clone().unwrap_or_default();
                game.time_up = true;
                game.pending.retain(|(_, said)| words::names(&secret, said));
                game.pending.iter().map(|(id, _)| id.clone()).collect()
            };
            if waiting.is_empty() {
                return self.end_time_up(tc);
            }
            // The object was named in time: its judgement is on the way.
            tc.log(json!({ "time_up_waits_for": waiting }));
            tc.think_after(GRACE, GRACE_OVER)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::tidy;

    #[test]
    fn tidies_a_models_secret() {
        assert_eq!(tidy("\"A rubber duck.\"\n"), "a rubber duck");
        assert_eq!(tidy("Anvil"), "Anvil");
        assert_eq!(tidy("a teapot"), "a teapot");
    }
}
