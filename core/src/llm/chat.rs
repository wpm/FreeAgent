//! Talking to a model: the [`Chat`] trait, what goes into a request and
//! what comes back, and [`Http`], which speaks OpenAI-compatible chat
//! completions.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use model_discovery::Endpoint;
use model_discovery::secret::Keys;
use reqwest::StatusCode;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One turn of a conversation with a model, after the system prompt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Turn {
    /// Something the model is told: another actor's message, a thought,
    /// or a note from the actor itself.
    User {
        /// The text.
        content: String,
    },
    /// What the model said: text, tool calls, or both.
    Assistant {
        /// Any text that came with the reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        /// The tools it called, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    /// What one of its tool calls returned.
    Tool {
        /// The id of the call this answers.
        tool_call_id: String,
        /// The result, for the model to read.
        content: String,
    },
}

/// One tool call in a model's reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// The call's id, which its result names.
    pub id: String,
    /// The tool called.
    pub name: String,
    /// Its arguments: a JSON object, or the raw text if the model wrote
    /// something that is not JSON.
    pub arguments: Value,
}

/// A tool as a model is shown it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// What the model calls it by.
    pub name: String,
    /// What it does and when to call it, for the model.
    pub description: String,
    /// Its arguments, as a JSON Schema object.
    pub parameters: Value,
}

/// Whether the model must call a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    /// It must call one.
    Required,
    /// It may answer with text instead.
    Auto,
}

/// One request to a model.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    /// The model's id on its endpoint.
    pub model: &'a str,
    /// The system prompt.
    pub system: &'a str,
    /// The conversation so far.
    pub turns: &'a [Turn],
    /// The tools it may call; none for a plain answer.
    pub tools: &'a [ToolSpec],
    /// Whether it must call one of them. Ignored without tools.
    pub tool_choice: ToolChoice,
    /// The sampling temperature; the model's own default when absent.
    pub temperature: Option<f64>,
    /// The most tokens the reply may have.
    pub max_tokens: u32,
}

/// A model's reply.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    /// Any text it wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The tools it called, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Whether the endpoint's content filter stopped it, before the model
    /// wrote anything or partway through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocked: bool,
    /// The endpoint's whole answer, as it was received, for the log: it may
    /// report more than is read here, such as token counts. `null` when
    /// there is none.
    #[serde(skip)]
    pub received: Value,
}

/// Why a request failed. The actor reads it: it retries a
/// [`Transient`](Self::Transient) failure, stops forcing tool calls on
/// [`ToolChoiceRefused`](Self::ToolChoiceRefused), and stops sending its
/// temperature on [`TemperatureRefused`](Self::TemperatureRefused).
#[derive(Debug)]
pub enum ChatError {
    /// The endpoint will not force a tool call with this model.
    ToolChoiceRefused(String),
    /// The endpoint will not take the request's temperature with this
    /// model.
    TemperatureRefused(String),
    /// A failure that may pass: the network, a rate limit, or a server
    /// error.
    Transient(anyhow::Error),
    /// A failure that will not pass by asking again.
    Fatal(anyhow::Error),
}

impl fmt::Display for ChatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatError::ToolChoiceRefused(detail) => {
                write!(f, "the endpoint refused to force a tool call: {detail}")
            }
            ChatError::TemperatureRefused(detail) => {
                write!(f, "the endpoint refused the temperature: {detail}")
            }
            ChatError::Transient(e) | ChatError::Fatal(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for ChatError {}

/// A model to talk to. Tests use a scripted one; [`Http`] is the real
/// thing.
#[async_trait(?Send)]
pub trait Chat {
    /// Sends `request` and waits for the reply.
    ///
    /// # Errors
    ///
    /// When the request fails; see [`ChatError`].
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError>;
}

/// How long a server has to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one reply may take.
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);

/// OpenAI-compatible chat completions: `POST {base_url}/chat/completions`,
/// with the endpoint's key as a Bearer token and its headers.
pub struct Http {
    client: reqwest::Client,
    endpoint: Endpoint,
    key: Option<SecretString>,
}

impl Http {
    /// Talks to `endpoint`, with its key from `keys`, read now.
    ///
    /// # Errors
    ///
    /// When the endpoint names a key that `keys` does not hold, or the
    /// keys cannot be read.
    ///
    /// # Panics
    ///
    /// If the TLS backend cannot start, which a build of this crate does
    /// not allow.
    pub fn new(endpoint: Endpoint, keys: &impl Keys) -> anyhow::Result<Self> {
        let key = match &endpoint.key_name {
            None => None,
            Some(name) => Some(keys.key(name)?.ok_or_else(|| {
                anyhow::anyhow!("no API key called {name} in the keychain or the environment")
            })?),
        };
        Ok(Http {
            client: reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .build()
                .expect("a client with rustls and a timeout builds"),
            endpoint,
            key,
        })
    }
}

/// The request's JSON, as OpenAI-compatible chat completions take it.
pub(crate) fn body(request: &Request<'_>) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": request.system })];
    for turn in request.turns {
        messages.push(match turn {
            // A model may reply with nothing at all, but endpoints refuse an
            // assistant message that has neither text nor tool calls.
            Turn::Assistant {
                content: None,
                tool_calls,
            } if tool_calls.is_empty() => continue,
            Turn::User { content } => json!({ "role": "user", "content": content }),
            Turn::Assistant {
                content,
                tool_calls,
            } => {
                let mut message = json!({ "role": "assistant", "content": content });
                if !tool_calls.is_empty() {
                    message["tool_calls"] = tool_calls
                        .iter()
                        .map(|call| {
                            let arguments = match &call.arguments {
                                Value::String(raw) => raw.clone(),
                                other => other.to_string(),
                            };
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": { "name": call.name, "arguments": arguments },
                            })
                        })
                        .collect();
                }
                message
            }
            Turn::Tool {
                tool_call_id,
                content,
            } => json!({ "role": "tool", "tool_call_id": tool_call_id, "content": content }),
        });
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "max_tokens": request.max_tokens,
    });
    if let Some(temperature) = request.temperature {
        body["temperature"] = json!(temperature);
    }
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|tool| json!({ "type": "function", "function": tool }))
            .collect();
        body["tool_choice"] = json!(request.tool_choice);
    }
    body
}

/// The reply in a chat completion's JSON.
pub(crate) fn reply(answer: Value) -> anyhow::Result<Reply> {
    let message = answer
        .pointer("/choices/0/message")
        .ok_or_else(|| anyhow::anyhow!("no message in the answer: {answer}"))?;
    let text = message["content"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
        .map(str::to_owned);
    let tool_calls = message["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|call| {
            let raw = call["function"]["arguments"].as_str().unwrap_or("{}");
            ToolCall {
                id: call["id"].as_str().unwrap_or_default().to_owned(),
                name: call["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                arguments: serde_json::from_str(raw)
                    .unwrap_or_else(|_| Value::String(raw.to_owned())),
            }
        })
        .collect();
    Ok(Reply {
        text,
        tool_calls,
        blocked: answer
            .pointer("/choices/0/finish_reason")
            .is_some_and(|reason| reason == "content_filter"),
        received: answer,
    })
}

/// Why the endpoint at `url` answered `request` with `status`, a failure,
/// and `text`.
fn refusal(url: &str, status: StatusCode, text: &str, request: &Request<'_>) -> ChatError {
    let detail: String = text.chars().take(500).collect();
    let error = anyhow::anyhow!("{url} answered {status}: {detail}");
    // No field says which parameter is refused (Anthropic's `param` is
    // null), so the message has to.
    let names = |parameter| detail.to_lowercase().contains(parameter);
    if status == StatusCode::BAD_REQUEST {
        if request.tool_choice == ToolChoice::Required
            && !request.tools.is_empty()
            && names("tool_choice")
        {
            return ChatError::ToolChoiceRefused(detail);
        }
        if request.temperature.is_some() && names("temperature") {
            return ChatError::TemperatureRefused(detail);
        }
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        ChatError::Transient(error)
    } else {
        ChatError::Fatal(error)
    }
}

#[async_trait(?Send)]
impl Chat for Http {
    async fn complete(&self, request: &Request<'_>) -> Result<Reply, ChatError> {
        let url = self.endpoint.url("chat/completions");
        let mut post = self
            .endpoint
            .apply_headers(self.client.post(&url))
            .timeout(REPLY_TIMEOUT)
            .json(&body(request));
        if let Some(key) = &self.key {
            post = post.bearer_auth(key.expose_secret());
        }
        let response = post
            .send()
            .await
            .map_err(|e| ChatError::Transient(anyhow::anyhow!("{url}: {}", e.without_url())))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| ChatError::Transient(anyhow::anyhow!("{url}: {}", e.without_url())))?;
        if !status.is_success() {
            return Err(refusal(&url, status, &text, request));
        }
        let answer: Value = serde_json::from_str(&text)
            .map_err(|e| ChatError::Fatal(anyhow::anyhow!("{url}: not JSON: {e}")))?;
        reply(answer).map_err(ChatError::Fatal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_openai_chat_completions_json() {
        let turns = [
            Turn::User {
                content: "[bob, bob/1] hi".into(),
            },
            Turn::Assistant {
                content: None,
                tool_calls: vec![ToolCall {
                    id: "c1".into(),
                    name: "say".into(),
                    arguments: json!({ "text": "hello" }),
                }],
            },
            Turn::Tool {
                tool_call_id: "c1".into(),
                content: "Said.".into(),
            },
        ];
        let tools = [ToolSpec {
            name: "say".into(),
            description: "Say it.".into(),
            parameters: json!({ "type": "object" }),
        }];
        let request = Request {
            model: "m",
            system: "Be brief.",
            turns: &turns,
            tools: &tools,
            tool_choice: ToolChoice::Required,
            temperature: None,
            max_tokens: 100,
        };
        let body = body(&request);
        assert_eq!(
            body["messages"][0],
            json!({ "role": "system", "content": "Be brief." })
        );
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"],
            json!({ "name": "say", "arguments": "{\"text\":\"hello\"}" })
        );
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["tool_choice"], "required");
        assert_eq!(body["tools"][0]["function"]["name"], "say");
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn a_reply_the_content_filter_stopped_is_told_from_an_empty_one() {
        // What Anthropic answers when it blocks a reply.
        let answer = |reason: &str| {
            json!({ "choices": [{
                "finish_reason": reason,
                "index": 0,
                "message": { "role": "assistant", "content": "" },
            }]})
        };
        assert!(reply(answer("content_filter")).unwrap().blocked);
        assert!(!reply(answer("stop")).unwrap().blocked);
    }

    #[test]
    fn a_refused_temperature_is_told_from_other_failures() {
        // What Anthropic answers for a model that takes no temperature.
        let refused = r#"{"error":{"code":"invalid_request_error","message":"temperature is deprecated for this model.","type":"invalid_request_error","param":null}}"#;
        let why = |status, text, temperature| {
            let request = Request {
                model: "m",
                system: "",
                turns: &[],
                tools: &[],
                tool_choice: ToolChoice::Auto,
                temperature,
                max_tokens: 100,
            };
            refusal("http://localhost/v1", status, text, &request)
        };
        assert!(matches!(
            why(StatusCode::BAD_REQUEST, refused, Some(0.7)),
            ChatError::TemperatureRefused(detail) if detail == refused
        ));
        // With none sent, there is nothing to leave out.
        assert!(matches!(
            why(StatusCode::BAD_REQUEST, refused, None),
            ChatError::Fatal(_)
        ));
        assert!(matches!(
            why(StatusCode::BAD_REQUEST, "no such model", Some(0.7)),
            ChatError::Fatal(_)
        ));
        assert!(matches!(
            why(StatusCode::TOO_MANY_REQUESTS, "slow down", Some(0.7)),
            ChatError::Transient(_)
        ));
    }

    #[test]
    fn reads_a_reply() {
        let answer = json!({ "choices": [{ "message": {
            "content": "",
            "tool_calls": [
                { "id": "c1", "type": "function",
                  "function": { "name": "say", "arguments": "{\"text\":\"hi\"}" } },
                { "id": "c2", "type": "function",
                  "function": { "name": "say", "arguments": "not json" } }
            ]
        }}]});
        let reply = reply(answer.clone()).unwrap();
        assert_eq!(reply.text, None);
        assert_eq!(reply.tool_calls[0].arguments, json!({ "text": "hi" }));
        assert_eq!(reply.tool_calls[1].arguments, json!("not json"));
        assert_eq!(reply.received, answer);
    }
}
