//! What an LLM actor's model can do: the [`Tool`] trait, and the tools
//! every LLM actor may be given: [`Say`], [`Wait`] and [`Think`]. The
//! [`social`](crate::social) module has two more, for players of social
//! games.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};

use super::LlmActor;
use super::chat::{Request, ToolChoice, Turn};
use crate::social::{CastVote, Speak};
use crate::{ActorSpec, Context, Message};

/// Something an LLM actor's model may call. A tool is the actor's own and
/// is not a message type: what other actors receive is still whatever it
/// sends. An app's rules can live in a tool's code, as Twenty Questions'
/// `classify` does.
///
/// A tool's own state lives in its struct, by the same convention as an
/// actor's (see [`Actor`](crate::Actor)).
#[async_trait(?Send)]
pub trait Tool {
    /// What the model calls it by.
    fn name(&self) -> &str;

    /// What it does and when to call it, for the model.
    fn description(&self) -> String;

    /// Its arguments, as a JSON Schema object.
    fn parameters(&self) -> Value;

    /// Whether the model may call it now. Asked as each model call begins:
    /// a tool that is not on offer is left out of that call, and if the
    /// model calls it anyway, it is told that it cannot now.
    fn offered(&self) -> bool {
        true
    }

    /// Called as each model call begins. With `reconsider: false`, a reply
    /// may act on something that has changed since its call began, so a tool
    /// can keep here what is current now, and act on that in
    /// [`call`](Self::call).
    fn asking(&self) {}

    /// Text added to the system prompt of every call, such as the state of
    /// a game. Asked again before each call.
    fn instructions(&self) -> Option<String> {
        None
    }

    /// Called once, when the actor handles its first message, before its
    /// model is first called.
    ///
    /// # Errors
    ///
    /// An error stops the run.
    async fn start(&self, _tc: &ToolContext<'_>) -> anyhow::Result<()> {
        Ok(())
    }

    /// Carries out one call with the model's `arguments`. Arguments that do
    /// not make sense are the model's mistake, not an error: say so in the
    /// result, and ask for another call.
    ///
    /// # Errors
    ///
    /// An error stops the run.
    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult>;

    /// Sees every message the actor receives from another actor, as it
    /// arrives and before the model does. A tool that must account for
    /// every message, such as a game host's, keeps track here.
    fn heard(&self, _message: &Message, _tc: &ToolContext<'_>) {}

    /// Handles a thought this tool set with [`ToolContext::think_after`],
    /// whose `data` it was given. Runs at once, even while the model is
    /// being called.
    ///
    /// # Errors
    ///
    /// An error stops the run.
    async fn thought(&self, _data: Value, _tc: &ToolContext<'_>) -> anyhow::Result<()> {
        Ok(())
    }
}

/// What a tool call gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    /// What the model reads as the call's result.
    pub content: String,
    /// Whether to call the model again at once, without waiting for a new
    /// message: to have it fix a mistake, or finish its work.
    pub call_again: bool,
}

impl ToolResult {
    /// A result that needs nothing more.
    pub fn done(content: impl Into<String>) -> Self {
        ToolResult {
            content: content.into(),
            call_again: false,
        }
    }

    /// A result the model must act on now: the model is called again.
    pub fn again(content: impl Into<String>) -> Self {
        ToolResult {
            content: content.into(),
            call_again: true,
        }
    }
}

/// What a tool reaches: the actor's [`Context`], its name and the others',
/// its model for a one-off question, and timers of its own.
pub struct ToolContext<'a> {
    pub(crate) ctx: &'a Context<'a>,
    pub(crate) actor: &'a LlmActor,
    pub(crate) tool: &'a str,
}

/// The key that marks a thought as a tool's: `{"tool": name, "data": …}`.
pub(crate) const TOOL_KEY: &str = "tool";

impl ToolContext<'_> {
    /// The actor's context, to send, log or stop through.
    pub fn context(&self) -> &Context<'_> {
        self.ctx
    }

    /// The actor's name.
    pub fn name(&self) -> &str {
        self.ctx.name()
    }

    /// The names of the run's other actors.
    pub fn others(&self) -> &[String] {
        &self.actor.others
    }

    /// Logs `data` under this tool's name: `{"tool": name, …data}` when
    /// `data` is an object.
    pub fn log(&self, data: impl Serialize) {
        let mut entry = json!({ TOOL_KEY: self.tool });
        match serde_json::to_value(data) {
            Ok(Value::Object(fields)) => {
                for (k, v) in fields {
                    entry[k] = v;
                }
            }
            Ok(other) => entry["data"] = other,
            Err(e) => entry["data"] = Value::String(e.to_string()),
        }
        self.ctx.log(entry);
    }

    /// Asks the actor's model `question` on its own, outside the actor's
    /// conversation and with no tools, and gives its answer. The question
    /// and answer are logged.
    ///
    /// # Errors
    ///
    /// When the model cannot be reached, or gives no text.
    pub async fn ask(&self, question: &str) -> anyhow::Result<String> {
        let turns = [Turn::User {
            content: question.to_owned(),
        }];
        let request = Request {
            model: &self.actor.model,
            system: "",
            turns: &turns,
            tools: &[],
            tool_choice: ToolChoice::Auto,
            temperature: None, // `complete` fills it in
            max_tokens: self.actor.max_tokens,
        };
        let mut call = self.actor.complete(self.ctx, request).await?;
        call.question = Some(question.to_owned());
        call.log(self.ctx);
        let answer = call
            .reply
            .text
            .ok_or_else(|| anyhow::anyhow!("the model gave no answer to {question:?}"))?;
        self.log(json!({ "asked": question, "answer": answer }));
        Ok(answer)
    }

    /// Has [`Tool::thought`] called with `data` once `delay` has passed,
    /// unless the run stops first (see [`Context::think_after`]).
    ///
    /// # Errors
    ///
    /// When `data` cannot be serialized.
    pub fn think_after(&self, delay: Duration, data: impl Serialize) -> anyhow::Result<()> {
        self.ctx.think_after(
            delay,
            json!({ TOOL_KEY: self.tool, "data": serde_json::to_value(data)? }),
        )
    }
}

/// Makes a tool for the actor `spec` describes, from its settings.
pub type MakeTool = fn(&ActorSpec) -> anyhow::Result<Box<dyn Tool>>;

/// The tools every LLM actor may name: `say`, `wait`, `think`, and for
/// social games `speak` and `vote`.
pub(crate) fn builtin() -> BTreeMap<String, MakeTool> {
    let mut tools: BTreeMap<String, MakeTool> = BTreeMap::new();
    tools.insert("say".into(), |_| Ok(Box::new(Say)));
    tools.insert("wait".into(), |_| Ok(Box::new(Wait)));
    tools.insert("think".into(), |_| Ok(Box::new(Think)));
    tools.insert("speak".into(), |_| Ok(Box::new(Speak::default())));
    tools.insert("vote".into(), |_| Ok(Box::new(CastVote::default())));
    tools
}

/// `say(text)`: says `text` to everyone else, as a broadcast.
pub struct Say;

#[async_trait(?Send)]
impl Tool for Say {
    fn name(&self) -> &str {
        "say"
    }

    fn description(&self) -> String {
        "Say something to everyone else. Everyone hears it.".into()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "text": { "type": "string", "description": "What to say." } },
            "required": ["text"],
        })
    }

    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        match arguments["text"].as_str().map(str::trim) {
            Some(text) if !text.is_empty() => {
                tc.context().send(None, text)?;
                Ok(ToolResult::done("Said."))
            }
            _ => Ok(ToolResult::again(
                "Nothing was said: say needs a non-empty \"text\".",
            )),
        }
    }
}

/// `wait()`: does nothing, so the model can choose to stay quiet.
pub struct Wait;

#[async_trait(?Send)]
impl Tool for Wait {
    fn name(&self) -> &str {
        "wait"
    }

    fn description(&self) -> String {
        "Say nothing for now, and wait for someone else to speak.".into()
    }

    fn parameters(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    async fn call(&self, _: Value, _: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        Ok(ToolResult::done("Waiting."))
    }
}

/// `think(text, after?)`: puts `text` on the actor's own queue as a
/// thought, at once or `after` a number of seconds. It reaches the model
/// like any other thought, so an actor can come back to something later, or
/// think again at once. Nothing limits how often: an actor may overthink.
pub struct Think;

/// The longest a thought may be put off: a year. The runtime's timers hold
/// little more.
const LONGEST: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// The delay `after` asks for, or `None` if it is not one.
fn delay(after: &Value) -> Option<Duration> {
    if after.is_null() {
        return Some(Duration::ZERO);
    }
    Duration::try_from_secs_f64(after.as_f64()?)
        .ok()
        .filter(|delay| *delay <= LONGEST)
}

#[async_trait(?Send)]
impl Tool for Think {
    fn name(&self) -> &str {
        "think"
    }

    fn description(&self) -> String {
        "Leave a note to yourself. Nobody else sees it. It comes back to you \
         as a message, at once or after a delay, and you can act on it then."
            .into()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "text": { "type": "string", "description": "The note." },
                "after": {
                    "type": "number",
                    "minimum": 0,
                    "description": "How many seconds from now it comes back. At once if left out.",
                },
            },
            "required": ["text"],
        })
    }

    async fn call(&self, arguments: Value, tc: &ToolContext<'_>) -> anyhow::Result<ToolResult> {
        let text = match arguments["text"].as_str().map(str::trim) {
            Some(text) if !text.is_empty() => text,
            _ => {
                return Ok(ToolResult::again(
                    "Nothing was noted: think needs a non-empty \"text\".",
                ));
            }
        };
        let Some(delay) = delay(&arguments["after"]) else {
            return Ok(ToolResult::again(
                "Nothing was noted: \"after\" is a number of seconds, zero or more and at most a year.",
            ));
        };
        if delay.is_zero() {
            tc.context().think(text)?;
        } else {
            tc.context().think_after(delay, text)?;
        }
        Ok(ToolResult::done("Noted."))
    }
}
