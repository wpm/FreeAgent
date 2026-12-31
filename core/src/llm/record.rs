//! What the log says of each model call.
//!
//! Every answered call has a `log` event of its own, whose data is
//! `{"model_call": …}`, a [`ModelCall`]. With the events before it, it is
//! enough to rebuild the request exactly, so that data for training can be
//! made from the log alone:
//!
//! - The transcript is every [`Added`] of the actor's calls so far, in
//!   order, with the reply of each call but this one after its own, where
//!   the call's [`Outcome`] says it was kept. After a call whose outcome is
//!   [`Outcome::Blocked`], the messages and notes added since the last reply
//!   kept are gone from it; tool results stay. A message's id is that of a
//!   `send` event, and reads as [`label`](super::label) writes it. A tool
//!   result's id is that of the last `{"tool_result": …}` before the call
//!   with that id.
//! - The system prompt is the last one logged.
//!
//! A one-off question a tool asks ([`ToolContext::ask`](super::ToolContext::ask))
//! is outside the transcript, and its entry holds the question itself.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::chat::{Reply, Request, ToolChoice, ToolSpec};
use crate::Context;

/// One call of a model, as the log has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelCall {
    /// What was added to the transcript since the actor's last call.
    pub added: Vec<Added>,
    /// A question asked on its own, outside the transcript, with an empty
    /// system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The system prompt, if it is the actor's first or has changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The tools on offer.
    pub tools: Vec<ToolSpec>,
    /// Whether the model had to call one.
    pub tool_choice: ToolChoice,
    /// The model's id on its endpoint.
    pub model: String,
    /// The temperature it was sent; `null` for the model's own.
    pub temperature: Option<f64>,
    /// The most tokens the reply could have.
    pub max_tokens: u32,
    /// How long the endpoint took to answer, in milliseconds.
    pub latency_ms: u64,
    /// What became of the reply.
    pub outcome: Outcome,
    /// The reply, as the actor read it.
    pub reply: Reply,
    /// The endpoint's whole answer, as it was received.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub received: Value,
}

impl ModelCall {
    /// The call that sent `request` and got `reply` after `latency`. It is
    /// for the caller to say what was added to the transcript, and to
    /// change the outcome if the reply is not acted on.
    pub(crate) fn new(request: &Request<'_>, mut reply: Reply, latency: Duration) -> Self {
        ModelCall {
            added: Vec::new(),
            question: None,
            system: None,
            tools: request.tools.to_vec(),
            tool_choice: request.tool_choice,
            model: request.model.to_owned(),
            temperature: request.temperature,
            max_tokens: request.max_tokens,
            latency_ms: u64::try_from(latency.as_millis()).unwrap_or(u64::MAX),
            outcome: Outcome::ActedOn,
            received: std::mem::take(&mut reply.received),
            reply,
        }
    }

    /// Logs the call through `ctx`.
    pub(crate) fn log(&self, ctx: &Context<'_>) {
        ctx.log(json!({ "model_call": self }));
    }
}

/// Something added to an actor's transcript, other than its own replies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Added {
    /// A message or a thought, by its id.
    Message(String),
    /// What a tool call returned, by the call's id.
    ToolResult(String),
    /// A note from the actor to its model, whole.
    Note(String),
}

/// What became of a model's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It was acted on, and is in the transcript.
    ActedOn,
    /// It called no tool. It is in the transcript, and the model is asked
    /// again. If it was empty, with no text either, requests leave it out.
    AskedAgain,
    /// It was thrown away, and is not in the transcript: messages had
    /// arrived, or the actor gave up asking for a tool call.
    ThrownAway,
    /// The endpoint's content filter stopped it. It is not in the
    /// transcript, and neither, from then on, are the messages and notes
    /// added since the last reply that is.
    Blocked,
}
