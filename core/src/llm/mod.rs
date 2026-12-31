//! The `llm` kind of actor: an actor that is a prompt.
//!
//! An [`LlmActor`] keeps its own transcript and acts only through tools
//! its model calls. Other actors' messages become user turns labelled with
//! the speaker and the message id (`[bob, bob/4] Should we ask if it's
//! alive?`); its own tool calls are assistant turns. The system prompt is
//! the prompt parts its settings name, joined, plus its name, the others'
//! names, and any instructions its tools add.
//!
//! One model call is in flight at a time. Messages that arrive during a
//! call wait. When the call returns and messages have arrived since it
//! began, the actor *reconsiders*: it logs the reply as a stale draft,
//! throws it away, and calls the model again with the new messages. Nobody
//! is ever blocked from speaking; the actor simply looks up before it
//! speaks.
//!
//! With the setting `reconsider: false` it does not look up: it acts on the
//! reply as it stands, and then calls the model again with the messages
//! that arrived.
//!
//! ```mermaid
//! stateDiagram-v2
//!   [*] --> Idle
//!   Idle --> Calling: message arrives
//!   Calling --> Calling: message arrives (it waits)
//!   Calling --> Deciding: model replies
//!   Deciding --> Calling: messages arrived (log the draft, reconsider)
//!   Deciding --> Calling: act on the tool calls, with messages waiting
//!   Deciding --> Idle: act on the tool calls
//! ```
//!
//! Each call is logged with what the model had in front of it, so that the
//! log alone tells what every reply answered (see [`ModelCall`]).
//!
//! The model is behind the [`Chat`] trait; [`Http`] speaks
//! OpenAI-compatible chat completions to the [`ModelSpec`]'s endpoint,
//! with its key from Free Agent's keychain ([`models`](crate::models)).
//!
//! # Settings
//!
//! ```yaml
//! prompts:
//!   friendly: You are friendly.
//! actors:
//!   alice:
//!     kind: llm
//!     prompt: [friendly]       # names from prompts:, joined in order
//!     tools: [say, wait]       # say, wait, think, speak and vote, or an app's own
//!     model:                   # usually in defaults:
//!       endpoint: { base_url: https://api.anthropic.com/v1, key_name: ANTHROPIC_API_KEY }
//!       model: claude-haiku-5-5
//!     temperature: 1.0         # optional
//!     max_tokens: 1024         # optional
//!     reconsider: true         # optional
//! ```
//!
//! Every reply must call a tool (`tool_choice: required`). Some models
//! refuse to be forced; when an endpoint refuses, the actor stops forcing
//! for the rest of the run and logs that it has. A reply with no tool call
//! is logged, and the model is asked again, up to [`MAX_NUDGES`] times.
//!
//! An endpoint's content filter may stop a reply, and goes on refusing for as
//! long as what it declined is in the transcript. So the messages the model
//! had yet to answer are dropped from its transcript, with a note in their
//! place that it missed something, and it is asked once more. If that is
//! blocked too, the actor waits for its next message. Every block is logged
//! as `{"blocked": {"dropped": [ids]}}`, the first since the last reply that
//! got through with an `announce`.
//!
//! Some models refuse a temperature. When an endpoint refuses the actor's,
//! the actor leaves it out for the rest of the run, so the model uses its
//! own, and logs an `announce` that says so. The configuration in the log
//! still has the temperature that was asked for; this entry, with
//! `"temperature": null`, records that it was not used.

mod chat;
mod record;
mod tool;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context as _, bail};
use async_trait::async_trait;
use model_discovery::ModelSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

pub use chat::{Chat, ChatError, Http, Reply, Request, ToolCall, ToolChoice, ToolSpec, Turn};
pub use record::{Added, ModelCall, Outcome};
pub use tool::{MakeTool, Say, Think, Tool, ToolContext, ToolResult, Wait};

use crate::social::Told;
use crate::{Actor, ActorSpec, Context, Message};

/// The name of the kind.
pub const KIND: &str = "llm";

/// The most tokens a reply may have, unless the settings say otherwise.
pub const DEFAULT_MAX_TOKENS: u32 = 1024;

/// How many times in a row the model is asked again for a reply with no
/// tool call, before the actor gives up until the next message.
pub const MAX_NUDGES: usize = 3;

/// What the model is told in place of messages dropped because its reply to
/// them was blocked.
const MISSED: &str = "(You missed some of what happened.)";

/// How many times in a row tools may ask for another call before the actor
/// waits for the next message instead.
const MAX_CALLS_AGAIN: usize = 5;

/// How many times a request that failed in a way that may pass is tried.
const ATTEMPTS: u32 = 3;

/// An LLM actor's settings, from its configuration merged with the
/// defaults. Other keys are left for its tools.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmSettings {
    /// Names of prompt parts, from the configuration's `prompts:`, joined
    /// in order.
    #[serde(default)]
    pub prompt: Vec<String>,
    /// The tools its model may call.
    #[serde(default)]
    pub tools: Vec<String>,
    /// The model it talks to.
    #[serde(default)]
    pub model: Option<ModelSpec>,
    /// The sampling temperature; the model's default when absent.
    #[serde(default)]
    pub temperature: Option<f64>,
    /// The most tokens a reply may have.
    #[serde(default = "max_tokens")]
    pub max_tokens: u32,
    /// Whether to throw a reply away and ask again when messages arrived
    /// while the model was being called. It does unless told not to.
    #[serde(default = "yes")]
    pub reconsider: bool,
}

fn max_tokens() -> u32 {
    DEFAULT_MAX_TOKENS
}

fn yes() -> bool {
    true
}

/// Builds `llm` actors, from the tools they may name.
#[derive(Clone)]
pub struct Kind {
    tools: BTreeMap<String, MakeTool>,
}

impl Default for Kind {
    fn default() -> Self {
        Kind {
            tools: tool::builtin(),
        }
    }
}

impl Kind {
    /// The kind with the built-in tools: `say`, `wait`, `think`, `speak`
    /// and `vote`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets actors name the tool `name`, made by `make`.
    ///
    /// # Panics
    ///
    /// When there is already a tool called `name`. That is a mistake in the
    /// program, which may put together the tools of several apps.
    #[must_use]
    pub fn tool(mut self, name: &str, make: MakeTool) -> Self {
        let before = self.tools.insert(name.to_owned(), make);
        assert!(before.is_none(), "there are two tools called {name:?}");
        self
    }

    /// Builds the actor `spec` describes, talking to its model over HTTP
    /// with keys from Free Agent's keychain.
    ///
    /// # Errors
    ///
    /// As [`build_with`](Self::build_with), or when the model's key cannot
    /// be found.
    pub fn build(&self, spec: &ActorSpec) -> anyhow::Result<Box<dyn Actor>> {
        let settings: LlmSettings = spec.read()?;
        let model = self.model(spec, &settings)?;
        #[cfg(feature = "os-keychain")]
        let keys = crate::models::keychain();
        #[cfg(not(feature = "os-keychain"))]
        let keys = model_discovery::secret::Environment;
        let chat = Http::new(model.endpoint.clone(), &keys)
            .with_context(|| format!("{:?}'s model, {}", spec.name, model.model))?;
        self.build_with(spec, Box::new(chat))
    }

    /// Builds the actor `spec` describes, talking to its model through
    /// `chat`.
    ///
    /// # Errors
    ///
    /// When the settings are malformed, name no model (and there is no
    /// default), or name a prompt part or tool that does not exist.
    pub fn build_with(
        &self,
        spec: &ActorSpec,
        chat: Box<dyn Chat>,
    ) -> anyhow::Result<Box<dyn Actor>> {
        Ok(Box::new(self.actor(spec, chat)?))
    }

    /// The actor itself, for tests that look inside it.
    fn actor(&self, spec: &ActorSpec, chat: Box<dyn Chat>) -> anyhow::Result<LlmActor> {
        let settings: LlmSettings = spec.read()?;
        let model = self.model(spec, &settings)?.model;
        let mut parts = Vec::new();
        for name in &settings.prompt {
            let Some(part) = spec.config.prompt(name) else {
                bail!(
                    "{:?} names a prompt part, {name:?}, that prompts: lacks",
                    spec.name
                );
            };
            parts.push(part.trim().to_owned());
        }
        let mut tools = Vec::new();
        for name in &settings.tools {
            let Some(make) = self.tools.get(name) else {
                bail!(
                    "{:?} names a tool, {name:?}, that does not exist",
                    spec.name
                );
            };
            tools.push(make(spec).with_context(|| format!("making tool {name:?}"))?);
        }
        let others: Vec<String> = spec
            .config
            .actors
            .keys()
            .filter(|n| *n != spec.name)
            .cloned()
            .collect();
        Ok(LlmActor {
            prompt: parts.join("\n\n"),
            others,
            model,
            temperature: settings.temperature,
            max_tokens: settings.max_tokens,
            reconsider: settings.reconsider,
            chat,
            tools,
            state: RefCell::new(State::default()),
        })
    }

    fn model(&self, spec: &ActorSpec, settings: &LlmSettings) -> anyhow::Result<ModelSpec> {
        settings.model.clone().with_context(|| {
            format!(
                "{:?} has no model: give it one, or put one in defaults:",
                spec.name
            )
        })
    }
}

/// An actor that is a prompt. See the [module](self) for how it behaves.
pub struct LlmActor {
    prompt: String,
    others: Vec<String>,
    model: String,
    temperature: Option<f64>,
    max_tokens: u32,
    reconsider: bool,
    chat: Box<dyn Chat>,
    tools: Vec<Box<dyn Tool>>,
    state: RefCell<State>,
}

/// Everything that changes, kept in one place.
struct State {
    /// The transcript the model sees.
    history: Vec<Turn>,
    /// What was added to it since the last call the log has.
    added: Vec<Added>,
    /// The ids of the messages in it that came after its last reply.
    unanswered: Vec<String>,
    /// Whether the endpoint's content filter stopped the last reply.
    blocked: bool,
    /// The system prompt the log had last.
    system: Option<String>,
    /// Turns that arrived while the model was being called, with their
    /// messages' ids.
    waiting: Vec<(String, Turn)>,
    /// Whether a model call (or a run of them) is in progress.
    busy: bool,
    /// Whether the tools have been started.
    started: bool,
    /// Whether tool calls are forced; turned off for good if the endpoint
    /// refuses.
    tool_choice: ToolChoice,
    /// Whether the endpoint has refused the actor's temperature, which is
    /// then left out for good.
    temperature_refused: bool,
}

impl State {
    /// Adds a reply of the model to the transcript.
    fn answer(&mut self, content: Option<String>, tool_calls: Vec<ToolCall>) {
        self.unanswered.clear();
        self.history.push(Turn::Assistant {
            content,
            tool_calls,
        });
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            history: Vec::new(),
            added: Vec::new(),
            unanswered: Vec::new(),
            blocked: false,
            system: None,
            waiting: Vec::new(),
            busy: false,
            started: false,
            tool_choice: ToolChoice::Required,
            temperature_refused: false,
        }
    }
}

/// How a message reads in the transcript: `[bob, bob/4] text`, or for a
/// thought `[thought, alice/1] text`. A string payload is its text; what a
/// game's environment tells its players ([`Told`]) is its words, from the
/// player who spoke them if one did; any other payload is written as JSON.
pub fn label(message: &Message) -> String {
    let told = Told::read(&message.payload);
    let who = match &told {
        _ if message.is_thought() => "thought".to_owned(),
        Some(Told {
            speaker: Some(speaker),
            discussion,
            ..
        }) => match discussion {
            Some(discussion) => format!("{speaker} in {discussion}"),
            None => speaker.clone(),
        },
        _ => message.from.clone(),
    };
    let text = match (&message.payload, told) {
        (Value::String(text), _) => text.clone(),
        (_, Some(told)) => told.words(),
        (other, None) => other.to_string(),
    };
    format!("[{who}, {}] {text}", message.id)
}

/// Sends `request`, trying again after a failure that may pass.
/// Gives the call as the log is to have it, reply and all.
async fn call_with_retries(chat: &dyn Chat, request: &Request<'_>) -> Result<ModelCall, ChatError> {
    let mut attempt = 1;
    loop {
        let began = Instant::now();
        match chat.complete(request).await {
            Ok(reply) => return Ok(ModelCall::new(request, reply, began.elapsed())),
            Err(ChatError::Transient(_)) if attempt < ATTEMPTS => {
                tokio::time::sleep(Duration::from_secs(u64::from(attempt))).await;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

impl LlmActor {
    fn tool_context<'a>(&'a self, ctx: &'a Context<'a>, tool: &'a str) -> ToolContext<'a> {
        ToolContext {
            ctx,
            actor: self,
            tool,
        }
    }

    /// The system prompt for the next call.
    fn system(&self, name: &str) -> String {
        let mut system = self.prompt.clone();
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str(&format!("Your name is {name}."));
        if !self.others.is_empty() {
            system.push_str(&format!(" The others here are {}.", self.others.join(", ")));
        }
        system.push_str(
            " Messages reach you as \"[sender, message id] text\"; \
             \"[thought, id]\" is a note to yourself. \
             You act only by calling your tools.",
        );
        for tool in &self.tools {
            if let Some(more) = tool.instructions() {
                system.push_str("\n\n");
                system.push_str(more.trim());
            }
        }
        system
    }

    /// The tools on offer now.
    fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .filter(|t| t.offered())
            .map(|t| ToolSpec {
                name: t.name().to_owned(),
                description: t.description(),
                parameters: t.parameters(),
            })
            .collect()
    }

    /// Sends `request` with the actor's temperature, or with none once the
    /// endpoint has refused it.
    pub(crate) async fn complete(
        &self,
        ctx: &Context<'_>,
        mut request: Request<'_>,
    ) -> Result<ModelCall, ChatError> {
        request.temperature = self
            .temperature
            .filter(|_| !self.state.borrow().temperature_refused);
        match call_with_retries(self.chat.as_ref(), &request).await {
            Err(ChatError::TemperatureRefused(detail)) => {
                // Another call in flight may have been refused first.
                let known =
                    std::mem::replace(&mut self.state.borrow_mut().temperature_refused, true);
                if !known && let Some(asked) = self.temperature {
                    ctx.log(json!({
                        "announce": format!(
                            "{}'s temperature of {asked} is ignored: {} refused it.",
                            ctx.name(),
                            self.model
                        ),
                        "temperature": null,
                        "refused": detail,
                    }));
                }
                request.temperature = None;
                call_with_retries(self.chat.as_ref(), &request).await
            }
            other => other,
        }
    }

    /// Calls the model with the transcript as it stands and the tools
    /// `tools`. The caller logs the call, once it knows what becomes of the
    /// reply.
    async fn ask(&self, ctx: &Context<'_>, tools: &[ToolSpec]) -> anyhow::Result<ModelCall> {
        let system = self.system(ctx.name());
        loop {
            let (turns, tool_choice) = {
                let state = self.state.borrow();
                (state.history.clone(), state.tool_choice)
            };
            let request = Request {
                model: &self.model,
                system: &system,
                turns: &turns,
                tools,
                tool_choice,
                temperature: None, // `complete` fills it in
                max_tokens: self.max_tokens,
            };
            match self.complete(ctx, request).await {
                Ok(mut call) => {
                    let mut state = self.state.borrow_mut();
                    call.added = std::mem::take(&mut state.added);
                    if state.system.as_ref() != Some(&system) {
                        state.system = Some(system.clone());
                        call.system = Some(system);
                    }
                    return Ok(call);
                }
                Err(ChatError::ToolChoiceRefused(detail)) => {
                    ctx.log(json!({ "tool_choice": "auto", "refused": detail }));
                    self.state.borrow_mut().tool_choice = ToolChoice::Auto;
                }
                Err(e) => {
                    return Err(anyhow::Error::new(e).context(format!("calling {}", self.model)));
                }
            }
        }
    }

    /// Drops from the transcript what the model had yet to answer when its
    /// reply was blocked, and logs that. Tool results stay, as endpoints
    /// refuse a tool call without one. Gives whether any message was
    /// dropped, so that there is something else to ask.
    fn drop_unanswered(&self, ctx: &Context<'_>) -> bool {
        let state = &mut *self.state.borrow_mut();
        let dropped = std::mem::take(&mut state.unanswered);
        let answered = state
            .history
            .iter()
            .rposition(|turn| matches!(turn, Turn::Assistant { .. }))
            .map_or(0, |last| last + 1);
        let mut unanswered = state.history.split_off(answered);
        let all = unanswered.len();
        unanswered.retain(|turn| !matches!(turn, Turn::User { .. }));
        let missed = unanswered.len() < all;
        state.history.append(&mut unanswered);
        if missed {
            state.history.push(Turn::User {
                content: MISSED.into(),
            });
            state.added.push(Added::Note(MISSED.into()));
        }
        let mut entry = json!({ "blocked": { "dropped": dropped } });
        if !std::mem::replace(&mut state.blocked, true) {
            entry["announce"] = json!(format!(
                "{}'s reply was blocked by the content filter for {}.",
                ctx.name(),
                self.model
            ));
        }
        ctx.log(entry);
        !dropped.is_empty()
    }

    /// Calls the model, and acts on what it says, until nothing more is
    /// waiting to be considered.
    async fn think(&self, ctx: &Context<'_>) -> anyhow::Result<()> {
        let mut nudges = 0;
        let mut again = 0;
        loop {
            {
                let state = &mut *self.state.borrow_mut();
                for (id, turn) in state.waiting.drain(..) {
                    state.history.push(turn);
                    state.unanswered.push(id.clone());
                    state.added.push(Added::Message(id));
                }
            }
            for tool in &self.tools {
                tool.asking();
            }
            let offered = self.specs();
            let mut call = self.ask(ctx, &offered).await?;
            let arrived: Vec<String> = self
                .state
                .borrow()
                .waiting
                .iter()
                .map(|(id, _)| id.clone())
                .collect();
            if call.reply.blocked {
                call.outcome = Outcome::Blocked;
                call.log(ctx);
                if self.drop_unanswered(ctx) || !arrived.is_empty() {
                    continue;
                }
                return Ok(());
            }
            self.state.borrow_mut().blocked = false;
            if self.reconsider && !arrived.is_empty() {
                call.outcome = Outcome::ThrownAway;
                call.log(ctx);
                ctx.log(json!({ "reconsider": { "draft": call.reply, "arrived": arrived } }));
                continue;
            }
            if call.reply.tool_calls.is_empty() {
                nudges += 1;
                let gives_up = nudges > MAX_NUDGES;
                call.outcome = if gives_up {
                    Outcome::ThrownAway
                } else {
                    Outcome::AskedAgain
                };
                call.log(ctx);
                ctx.log(json!({ "no_tool_call": call.reply }));
                if gives_up {
                    if arrived.is_empty() {
                        return Ok(());
                    }
                    // Whatever was said during the call is still heard.
                    nudges = 0;
                    continue;
                }
                let mut state = self.state.borrow_mut();
                state.answer(call.reply.text, vec![]);
                let note = "(Reply by calling one of your tools.)";
                state.history.push(Turn::User {
                    content: note.into(),
                });
                state.added.push(Added::Note(note.into()));
                continue;
            }
            call.log(ctx);
            let reply = call.reply;
            nudges = 0;
            self.state
                .borrow_mut()
                .answer(reply.text.clone(), reply.tool_calls.clone());
            let mut call_again = false;
            for call in &reply.tool_calls {
                ctx.log(json!({ "tool_call": call }));
                let result = match self.tools.iter().find(|t| t.name() == call.name) {
                    Some(tool) if !offered.iter().any(|o| o.name == tool.name()) => {
                        ToolResult::again(format!("{} is not available now.", tool.name()))
                    }
                    Some(tool) => {
                        let tc = self.tool_context(ctx, tool.name());
                        tool.call(call.arguments.clone(), &tc).await?
                    }
                    None => ToolResult::again(format!("There is no tool called {:?}.", call.name)),
                };
                call_again |= result.call_again;
                ctx.log(json!({
                    "tool_result": { "id": call.id, "content": result.content }
                }));
                let mut state = self.state.borrow_mut();
                state.history.push(Turn::Tool {
                    tool_call_id: call.id.clone(),
                    content: result.content,
                });
                state.added.push(Added::ToolResult(call.id.clone()));
            }
            let more_arrived = !self.state.borrow().waiting.is_empty();
            if call_again {
                again += 1;
                if again > MAX_CALLS_AGAIN {
                    ctx.log(json!({ "gave_up": "tools kept asking for another call" }));
                    // Whatever was said during the call is still heard.
                    if !more_arrived {
                        return Ok(());
                    }
                    again = 0;
                }
            }
            if !(call_again || more_arrived) {
                return Ok(());
            }
        }
    }
}

#[async_trait(?Send)]
impl Actor for LlmActor {
    async fn handle(&self, message: Message, ctx: &Context) -> anyhow::Result<()> {
        // A tool's own thought goes straight to the tool, at once.
        if message.is_thought()
            && let Some(name) = message.payload.get(tool::TOOL_KEY).and_then(Value::as_str)
            && let Some(tool) = self.tools.iter().find(|t| t.name() == name)
        {
            let tc = self.tool_context(ctx, tool.name());
            return tool.thought(message.payload["data"].clone(), &tc).await;
        }
        if !message.is_thought() {
            for tool in &self.tools {
                tool.heard(&message, &self.tool_context(ctx, tool.name()));
            }
        }
        let turn = Turn::User {
            content: label(&message),
        };
        {
            let mut state = self.state.borrow_mut();
            state.waiting.push((message.id.clone(), turn));
            if state.busy {
                return Ok(());
            }
            state.busy = true;
        }
        let result = async {
            if !self.state.borrow().started {
                self.state.borrow_mut().started = true;
                for tool in &self.tools {
                    tool.start(&self.tool_context(ctx, tool.name())).await?;
                }
            }
            self.think(ctx).await
        }
        .await;
        self.state.borrow_mut().busy = false;
        result
    }
}

#[cfg(test)]
mod tests;
