//! The host's one tool, `classify`, whose code is the game's rules.
//!
//! The host's model classifies every message by id: whether it is
//! addressed to the host, and whether it is a question, a guess or
//! chatter, with the answer and the host's reply. The code does the rest:
//! it checks that every message was classified, numbers the questions,
//! announces them, decides a win by the name, blocks replies that give
//! the name away, and ends the game.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::time::Duration;

use async_trait::async_trait;
use free_agent::llm::{Tool, ToolContext, ToolResult};
use free_agent::{ActorSpec, Message};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::words;

/// How many questions the players have, guesses included.
pub const QUESTIONS: u32 = 20;

/// How long a game may take, unless the host's settings say otherwise.
pub const TIME_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The thought that ends the game when its time is up.
const TIME_UP: &str = "time up";

/// The host's settings that `classify` reads.
#[derive(Debug, Deserialize)]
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
    over: bool,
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
    let settings: HostSettings = serde_json::from_value(Value::Object(spec.settings.clone()))?;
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
        let mut entry = json!({ "announce": announce });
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
        if c.kind == Kind::Guess && answer == Answer::Yes {
            if words::names(&secret, said) {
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
        // Logged before the host says anything, so a front end shows the
        // object first.
        tc.log(json!({
            "secret": secret,
            "source": if from_config { "config" } else { "model" },
            "announce": format!("The object is {secret}. The game begins: {limit} questions, {minutes}"),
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
        self.game
            .borrow_mut()
            .pending
            .push((message.id.clone(), text));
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
                } else {
                    "no such message"
                };
                tc.log(json!({ "ignored": c, "reason": reason }));
                continue;
            };
            tc.log(json!({ "classification": c }));
            self.judge(tc, c, &said)?;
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
        if data == TIME_UP && !self.game.borrow().over {
            let secret = self.game.borrow().secret.clone().unwrap_or_default();
            self.end(
                tc,
                &format!("Time's up, so I win. It was {secret}."),
                format!("Time's up: the host wins. It was {secret}"),
                "time_up",
            )?;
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
