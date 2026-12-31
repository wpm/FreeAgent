//! What an `llm` player does at a [`Table`](super::Table): the tools
//! `speak` and `vote`.
//!
//! Each learns what is open from what the environment tells the player, and
//! keeps what was open when the model's call began, which is what the
//! model's reply is about.

use std::cell::RefCell;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{Act, Change, Choice, Told, in_words};
use crate::llm::{Tool, ToolContext, ToolResult};
use crate::{Message, to};

/// What a tool knows to be open: now, and when the model's call began.
struct Open<T> {
    now: Vec<T>,
    asked: Vec<T>,
}

impl<T: Clone> Default for Open<T> {
    fn default() -> Self {
        Open {
            now: Vec::new(),
            asked: Vec::new(),
        }
    }
}

impl<T: Clone> Open<T> {
    fn asking(&mut self) {
        self.asked.clone_from(&self.now);
    }
}

/// The one of `open` that `arguments` name under `key`, which they need not
/// if there is only one. `Err` tells the model its mistake.
fn pick<'a, T>(
    open: &'a [T],
    arguments: &Value,
    key: &str,
    id: impl Fn(&T) -> &str,
) -> Result<&'a T, ToolResult> {
    if let [only] = open {
        return Ok(only);
    }
    let named = arguments[key].as_str();
    open.iter().find(|o| Some(id(o)) == named).ok_or_else(|| {
        let ids: Vec<&str> = open.iter().map(&id).collect();
        ToolResult::again(format!(
            "Nothing was done: \"{key}\" must be one of {}.",
            ids.join(", ")
        ))
    })
}

/// A discussion the player may speak in.
#[derive(Clone)]
struct Talk {
    id: String,
    /// The environment that opened it.
    through: String,
}

/// `speak(text)`: says `text` in a discussion open to the player. With more
/// than one open, `discussion` says which.
#[derive(Default)]
pub struct Speak {
    open: RefCell<Open<Talk>>,
}

#[async_trait(?Send)]
impl Tool for Speak {
    fn name(&self) -> &str {
        "speak"
    }

    fn description(&self) -> String {
        "Say something to everyone in the discussion.".into()
    }

    fn parameters(&self) -> Value {
        let open = self.open.borrow();
        let mut parameters = json!({
            "type": "object",
            "properties": { "text": { "type": "string", "description": "What to say." } },
            "required": ["text"],
        });
        if open.now.len() > 1 {
            let ids: Vec<&str> = open.now.iter().map(|t| t.id.as_str()).collect();
            parameters["properties"]["discussion"] = json!({
                "type": "string", "enum": ids, "description": "Which discussion to say it in.",
            });
            parameters["required"] = json!(["text", "discussion"]);
        }
        parameters
    }

    fn offered(&self) -> bool {
        !self.open.borrow().now.is_empty()
    }

    fn asking(&self) {
        self.open.borrow_mut().asking();
    }

    fn heard(&self, message: &Message, _: &ToolContext<'_>) {
        let open = &mut self.open.borrow_mut().now;
        for change in Told::read(&message.payload).unwrap_or_default().changes {
            match change {
                Change::MaySpeak { discussion } => open.push(Talk {
                    id: discussion,
                    through: message.from.clone(),
                }),
                Change::Closed { id } => open.retain(|t| t.id != id),
                Change::MayVote { .. } | Change::Voted { .. } | Change::Result { .. } => {}
            }
        }
    }

    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        let text = match arguments["text"].as_str().map(str::trim) {
            Some(text) if !text.is_empty() => text,
            _ => {
                return Ok(ToolResult::again(
                    "Nothing was said: speak needs a non-empty \"text\".",
                ));
            }
        };
        let open = self.open.borrow();
        let talk = match pick(&open.asked, &arguments, "discussion", |t| &t.id) {
            Ok(talk) => talk,
            Err(mistake) => return Ok(mistake),
        };
        // Sent even if it is too late, for the environment to drop and log.
        tc.context().send(
            to(&talk.through),
            Act::Speak {
                discussion: talk.id.clone(),
                text: text.to_owned(),
            },
        )?;
        Ok(ToolResult::done(
            if open.now.iter().any(|t| t.id == talk.id) {
                "Said."
            } else {
                "You spoke too late, and nobody heard you: that discussion has closed."
            },
        ))
    }
}

/// A ballot the player has a vote in.
#[derive(Clone)]
struct Paper {
    id: String,
    /// The environment that opened it.
    through: String,
    question: String,
    options: Vec<String>,
    choose: usize,
    changes: bool,
    /// The player's vote standing.
    cast: Option<Choice>,
}

impl Paper {
    /// Whether there is anything the player may do with it.
    fn usable(&self) -> bool {
        self.changes || self.cast.is_none()
    }

    /// The vote in `arguments`, or what is wrong with it.
    fn read(&self, arguments: &Value) -> Result<Option<Choice>, String> {
        if arguments["withdraw"] == true {
            return match self.cast {
                Some(_) => Ok(None),
                None => Err("you have no vote to withdraw".into()),
            };
        }
        let choice: Option<Choice> = match &arguments["choice"] {
            Value::String(one) => Some(Choice::from([one.clone()])),
            Value::Array(some) => some
                .iter()
                .map(|option| option.as_str().map(str::to_owned))
                .collect(),
            _ => None,
        };
        choice
            .filter(|c| c.len() == self.choose && c.iter().all(|o| self.options.contains(o)))
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "\"choice\" must be {} of {}",
                    self.choose,
                    self.options.join(", ")
                )
            })
    }
}

/// `vote(choice)`: votes in a ballot the player has a vote in, or changes
/// its vote. `withdraw` takes it back. With more than one ballot open,
/// `ballot` says which.
#[derive(Default)]
pub struct CastVote {
    open: RefCell<Open<Paper>>,
}

#[async_trait(?Send)]
impl Tool for CastVote {
    fn name(&self) -> &str {
        "vote"
    }

    fn description(&self) -> String {
        let open = self.open.borrow();
        let mut about = "Vote, or change your vote.".to_owned();
        let usable: Vec<&Paper> = open.now.iter().filter(|p| p.usable()).collect();
        for paper in &usable {
            about.push('\n');
            if usable.len() > 1 {
                about.push_str(&format!("{}: ", paper.id));
            }
            about.push_str(&paper.question);
            if usable.len() > 1 {
                about.push_str(&format!(
                    " Choose {} of {}.",
                    paper.choose,
                    paper.options.join(", ")
                ));
            }
            if let Some(cast) = &paper.cast {
                about.push_str(&format!(" Your vote now is for {}.", in_words(cast)));
            }
        }
        about
    }

    fn parameters(&self) -> Value {
        let open = self.open.borrow();
        let usable: Vec<&Paper> = open.now.iter().filter(|p| p.usable()).collect();
        // The options of every ballot; which has which is in the
        // description.
        let mut options: Vec<&str> = Vec::new();
        for option in usable.iter().flat_map(|p| &p.options) {
            if !options.contains(&option.as_str()) {
                options.push(option);
            }
        }
        let one = json!({ "type": "string", "enum": options });
        let mut choice = if usable.iter().all(|p| p.choose == 1) {
            one
        } else {
            let mut some = json!({ "type": "array", "items": one, "uniqueItems": true });
            if let [only] = usable[..] {
                some["minItems"] = json!(only.choose);
                some["maxItems"] = json!(only.choose);
            }
            some
        };
        choice["description"] = json!("Your vote.");
        let mut parameters = json!({
            "type": "object",
            "properties": { "choice": choice },
            "required": ["choice"],
        });
        if usable.iter().any(|p| p.cast.is_some()) {
            parameters["properties"]["withdraw"] = json!({
                "type": "boolean",
                "description": "True to take your vote back, with no other choice.",
            });
            parameters["required"] = json!([]);
        }
        if usable.len() > 1 {
            let ids: Vec<&str> = usable.iter().map(|p| p.id.as_str()).collect();
            parameters["properties"]["ballot"] = json!({
                "type": "string", "enum": ids, "description": "Which ballot to vote in.",
            });
            if let Some(required) = parameters["required"].as_array_mut() {
                required.push("ballot".into());
            }
        }
        parameters
    }

    fn offered(&self) -> bool {
        self.open.borrow().now.iter().any(Paper::usable)
    }

    fn asking(&self) {
        self.open.borrow_mut().asking();
    }

    fn heard(&self, message: &Message, _: &ToolContext<'_>) {
        let open = &mut self.open.borrow_mut().now;
        for change in Told::read(&message.payload).unwrap_or_default().changes {
            match change {
                Change::MayVote {
                    ballot,
                    question,
                    options,
                    choose,
                    changes,
                } => open.push(Paper {
                    id: ballot,
                    through: message.from.clone(),
                    question,
                    options,
                    choose,
                    changes,
                    cast: None,
                }),
                Change::Closed { id } => open.retain(|p| p.id != id),
                Change::MaySpeak { .. } | Change::Voted { .. } | Change::Result { .. } => {}
            }
        }
    }

    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        let open = &mut *self.open.borrow_mut();
        let usable: Vec<Paper> = open.asked.iter().filter(|p| p.usable()).cloned().collect();
        let paper = match pick(&usable, &arguments, "ballot", |p| &p.id) {
            Ok(paper) => paper,
            Err(mistake) => return Ok(mistake),
        };
        // A reply may vote twice, so what is cast is what is cast now.
        let now = open.now.iter_mut().find(|p| p.id == paper.id);
        let cast = now.as_ref().map_or(&paper.cast, |p| &p.cast).clone();
        let paper = Paper {
            cast,
            ..paper.clone()
        };
        if !paper.usable() {
            return Ok(ToolResult::done("You have voted, and that vote stands."));
        }
        let choice = match paper.read(&arguments) {
            Ok(choice) => choice,
            Err(mistake) => {
                return Ok(ToolResult::again(format!("You did not vote: {mistake}.")));
            }
        };
        // Sent even if it is too late, for the environment to drop and log.
        tc.context().send(
            to(&paper.through),
            Act::Vote {
                ballot: paper.id.clone(),
                choice: choice.clone(),
            },
        )?;
        let Some(now) = now else {
            return Ok(ToolResult::done(
                "You were too late, and your vote does not count: that ballot has closed.",
            ));
        };
        let result = match &choice {
            Some(choice) => format!("You voted for {}.", in_words(choice)),
            None => "You took your vote back.".into(),
        };
        now.cast = choice;
        Ok(ToolResult::done(result))
    }
}
