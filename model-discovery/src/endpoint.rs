//! What a configuration names: an endpoint and a model on it.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::secret::KeyName;

/// The headers an API needs on every request, by base URL, from
/// `required_headers.yaml` in this module's source.
static REQUIRED_HEADERS: LazyLock<BTreeMap<String, BTreeMap<String, String>>> =
    LazyLock::new(|| {
        serde_yaml_ng::from_str(include_str!("required_headers.yaml"))
            .expect("required_headers.yaml maps URLs to headers (a test checks it)")
    });

/// An OpenAI-compatible API: its base URL, such as
/// `https://api.anthropic.com/v1`, and the name of its API key, if it
/// needs one. The key itself is never here, so an endpoint can be written
/// to a settings file, a configuration or a log.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Endpoint {
    /// The URL every path of the API is under, with or without a final
    /// `/`.
    pub base_url: String,
    /// The keychain entry, or environment variable, that holds the key.
    /// A local server, such as Ollama, needs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_name: Option<KeyName>,
    /// Headers of the user's own to send with every request, beyond the
    /// key. Those an API is known to need, such as Anthropic's
    /// `anthropic-version`, are sent without being listed here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

impl Endpoint {
    /// An endpoint at `base_url` whose key is `key_name`.
    pub fn new(base_url: impl Into<String>, key_name: Option<KeyName>) -> Self {
        Self {
            base_url: base_url.into(),
            key_name,
            headers: BTreeMap::new(),
        }
    }

    /// The same endpoint, also sending header `name` with `value`.
    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }

    /// Adds this endpoint's headers to `request`, and those its API is
    /// known to need on every request. A header the endpoint sets itself
    /// replaces the known one. Every request to an endpoint goes through
    /// here.
    pub fn apply_headers(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let required = REQUIRED_HEADERS.get(self.base_url.trim_end_matches('/'));
        for (name, value) in required.into_iter().flatten() {
            if !self
                .headers
                .keys()
                .any(|own| own.eq_ignore_ascii_case(name))
            {
                request = request.header(name, value);
            }
        }
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        request
    }

    /// The URL of `path` under the base URL: `models` gives
    /// `{base_url}/models`.
    pub fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base_url.trim_end_matches('/'))
    }

    /// The same endpoint, its base URL without a final `/`: two endpoints
    /// that differ only in that are one.
    pub(crate) fn normalized(&self) -> Self {
        Self {
            base_url: self.base_url.trim_end_matches('/').to_string(),
            key_name: self.key_name.clone(),
            headers: self.headers.clone(),
        }
    }
}

/// One model an endpoint offers, as its `/models` list describes it.
///
/// The standard gives only `id`. Whatever else a provider says, such as
/// Anthropic's `display_name` and `max_input_tokens`, is kept as it came
/// in `extra`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// What a request names the model by, such as `claude-opus-4-1`.
    pub id: String,
    /// The provider's other fields, unread.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl ModelInfo {
    /// A model known by `id` alone.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            extra: serde_json::Map::new(),
        }
    }

    /// The provider's name for people, when it gives one (Anthropic's
    /// `display_name`, OpenRouter's `name`), otherwise the id.
    pub fn display_name(&self) -> &str {
        ["display_name", "name"]
            .iter()
            .find_map(|field| self.extra.get(*field)?.as_str())
            .unwrap_or(&self.id)
    }

    /// Everything the provider says about the model beyond its id, as
    /// YAML for people to read, sorted by field: empty when it says nothing
    /// more.
    ///
    /// # Panics
    ///
    /// Never: any JSON value can be written as YAML.
    pub fn details(&self) -> String {
        if self.extra.is_empty() {
            String::new()
        } else {
            let sorted: BTreeMap<_, _> = self.extra.iter().collect();
            serde_yaml_ng::to_string(&sorted).expect("JSON values are YAML")
        }
    }
}

/// A model on an endpoint: what a picker produces, and what a
/// configuration holds to name the model it uses.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelSpec {
    /// Where the model is.
    pub endpoint: Endpoint,
    /// The model's id there.
    pub model: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The headers of a request to `endpoint`.
    fn sent(endpoint: &Endpoint) -> reqwest::header::HeaderMap {
        endpoint
            .apply_headers(reqwest::Client::new().get(endpoint.url("models")))
            .build()
            .unwrap()
            .headers()
            .clone()
    }

    #[test]
    fn a_url_is_under_the_base_url_with_or_without_its_final_slash() {
        let bare = Endpoint::new("https://api.example.com/v1", None);
        let slashed = Endpoint::new("https://api.example.com/v1/", None);
        assert_eq!(bare.url("models"), "https://api.example.com/v1/models");
        assert_eq!(slashed.url("models"), bare.url("models"));
        assert_eq!(slashed.normalized(), bare);
    }

    #[test]
    fn a_model_keeps_every_field_its_provider_gives() {
        let json = r#"{"id": "claude-x", "type": "model", "display_name": "Claude X"}"#;
        let model: ModelInfo = serde_json::from_str(json).unwrap();
        assert_eq!(model.id, "claude-x");
        assert_eq!(model.display_name(), "Claude X");
        assert_eq!(model.extra["type"], "model");
        let back = serde_json::to_value(&model).unwrap();
        assert_eq!(
            back,
            serde_json::from_str::<serde_json::Value>(json).unwrap()
        );
        assert_eq!(ModelInfo::new("gpt-x").display_name(), "gpt-x");
        // Sorted by field name.
        assert_eq!(model.details(), "display_name: Claude X\ntype: model\n");
        assert_eq!(ModelInfo::new("gpt-x").details(), "");
    }

    #[test]
    fn an_endpoint_may_carry_headers() {
        let yaml = "base_url: https://api.example.com/v1\nheaders:\n  org: mine\n";
        let endpoint: Endpoint = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(serde_yaml_ng::to_string(&endpoint).unwrap(), yaml);
        let sent = sent(&endpoint);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent["org"], "mine");
    }

    #[test]
    fn headers_an_api_needs_are_sent_but_never_written() {
        for url in [
            "https://api.anthropic.com/v1",
            "https://api.anthropic.com/v1/",
        ] {
            let yaml = format!("base_url: {url}\nkey_name: ANTHROPIC_API_KEY\n");
            let endpoint: Endpoint = serde_yaml_ng::from_str(&yaml).unwrap();
            assert_eq!(sent(&endpoint)["anthropic-version"], "2023-06-01");
            assert_eq!(serde_yaml_ng::to_string(&endpoint).unwrap(), yaml);
        }
        // What a picker offers, and so what a configuration saves, does not
        // repeat them.
        assert!(crate::builtin().values().all(|e| e.headers.is_empty()));
    }

    #[test]
    fn an_endpoint_s_own_header_replaces_the_one_its_api_needs() {
        let endpoint = Endpoint::new("https://api.anthropic.com/v1", None)
            .with_header("Anthropic-Version", "2099-01-01");
        let sent = sent(&endpoint);
        let versions: Vec<_> = sent.get_all("anthropic-version").iter().collect();
        assert_eq!(versions, ["2099-01-01"]);
    }

    #[test]
    fn a_spec_reads_as_yaml_naming_the_key_but_never_holding_it() {
        let yaml = "endpoint:\n  base_url: https://api.anthropic.com/v1\n  key_name: ANTHROPIC_API_KEY\nmodel: claude-x\n";
        let spec: ModelSpec = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(spec.model, "claude-x");
        assert_eq!(serde_yaml_ng::to_string(&spec).unwrap(), yaml);
    }
}
