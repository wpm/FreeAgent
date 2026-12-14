//! The models each endpoint offers, fetched once and shared.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures::future::BoxFuture;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::secret::{KeyName, Keys};
use crate::{Endpoint, ModelInfo, ModelSpec};

/// What one endpoint offers, as of when it was fetched, and whether it
/// answered when last asked. The whole list carries its provenance and
/// time once, as every model in a fetch shares them.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    /// Where the list came from.
    pub endpoint: Endpoint,
    /// When the list was fetched; `None` if it never has been.
    pub fetched_at: Option<SystemTime>,
    /// The models, in the order the endpoint gave them. Kept through a
    /// failed refresh: an old list is better than none. Shared, not
    /// copied, by every clone of the listing: a picker asks for it often,
    /// and some lists are long (OpenRouter's has hundreds of models, each
    /// with a description and prices).
    pub models: Arc<[ModelInfo]>,
    /// Whether a fresh list is being fetched.
    pub refreshing: bool,
    /// How the last fetch went, and when; `None` before the first one in
    /// this run.
    pub check: Option<Check>,
}

/// One attempt to fetch an endpoint's list: the stand-in for a health
/// check, which the OpenAI-compatible API does not have.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// When the fetch ended.
    pub at: SystemTime,
    /// What came of it.
    pub outcome: Result<(), FetchError>,
}

/// Whether an endpoint lists a model, by [`Listing::vet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vetting {
    /// It does.
    Listed,
    /// It did not, in the list fetched at `fetched_at`: warn.
    NotListed {
        /// When the list without the model was fetched.
        fetched_at: SystemTime,
    },
    /// No list has been fetched, so there is no knowing.
    Unknown,
}

/// How an endpoint is doing, for a picker to show beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Not asked yet in this run.
    Unchecked,
    /// Its last fetch worked.
    Healthy,
    /// It refused the key, or there is no key to give it.
    AuthFailed,
    /// It could not be reached, or is failing on its side (a 5xx).
    Unreachable,
    /// It answered, but not with a model list.
    Broken,
}

impl Listing {
    /// An endpoint's listing before anything is fetched.
    fn empty(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            fetched_at: None,
            models: Arc::from([]),
            refreshing: false,
            check: None,
        }
    }

    /// Whether the list is older than `ttl` at `now`, or was never
    /// fetched.
    pub fn is_stale(&self, ttl: Duration, now: SystemTime) -> bool {
        self.fetched_at
            .is_none_or(|at| now.duration_since(at).is_ok_and(|age| age >= ttl))
    }

    /// The model named `id`, if the list has it.
    pub fn model(&self, id: &str) -> Option<&ModelInfo> {
        self.models.iter().find(|model| model.id == id)
    }

    /// What the list says about the model `id`, which a configuration
    /// names: a model it does not list is a warning, never an error, as
    /// the list may be stale or the provider may hide some models.
    pub fn vet(&self, id: &str) -> Vetting {
        match self.fetched_at {
            None => Vetting::Unknown,
            Some(_) if self.model(id).is_some() => Vetting::Listed,
            Some(fetched_at) => Vetting::NotListed { fetched_at },
        }
    }

    /// How the endpoint is doing, by its last fetch.
    pub fn health(&self) -> Health {
        match &self.check {
            None => Health::Unchecked,
            Some(Check {
                outcome: Ok(()), ..
            }) => Health::Healthy,
            Some(Check {
                outcome: Err(error),
                ..
            }) => error.health(),
        }
    }

    /// Whether the endpoint worked before but failed its last fetch: the
    /// one a picker marks with a red X.
    pub fn has_gone_down(&self) -> bool {
        self.fetched_at.is_some() && !matches!(self.health(), Health::Healthy | Health::Unchecked)
    }

    /// The error from the last fetch, if it failed.
    pub fn error(&self) -> Option<&FetchError> {
        self.check.as_ref()?.outcome.as_ref().err()
    }
}

/// Why fetching a model list failed. Never carries a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// The endpoint needs a key, and there is none by its name.
    #[error("no API key named {0}: store it in the keychain or set the environment variable")]
    MissingKey(KeyName),
    /// The keys could not be read: what went wrong, never the key.
    #[error("{0}")]
    Keychain(String),
    /// The endpoint answered with an error.
    #[error("{url} answered {status}: {body}")]
    Status {
        /// What was asked for.
        url: String,
        /// The HTTP status code.
        status: u16,
        /// The start of the answer's body.
        body: String,
    },
    /// The endpoint could not be reached, or stopped answering.
    #[error("could not reach {url}: {detail}")]
    Transport {
        /// What was asked for.
        url: String,
        /// What went wrong.
        detail: String,
    },
    /// The endpoint answered, but not with what was asked for.
    #[error("{url} sent no model list: {detail}")]
    Decode {
        /// What was asked for.
        url: String,
        /// Why the answer could not be read.
        detail: String,
    },
}

impl FetchError {
    /// What the failure says about the endpoint's health.
    pub fn health(&self) -> Health {
        match self {
            Self::MissingKey(_) | Self::Keychain(_) => Health::AuthFailed,
            Self::Status {
                status: 401 | 403, ..
            } => Health::AuthFailed,
            Self::Status { status, .. } if *status >= 500 => Health::Unreachable,
            Self::Transport { .. } => Health::Unreachable,
            Self::Status { .. } | Self::Decode { .. } => Health::Broken,
        }
    }
}

/// Fetches an endpoint's model list. [`Http`] does it over the network;
/// a test can do it in memory.
pub trait Fetch: Send + Sync + 'static {
    /// A future of `endpoint`'s models, which needs nothing borrowed.
    fn fetch(&self, endpoint: &Endpoint) -> BoxFuture<'static, Result<Vec<ModelInfo>, FetchError>>;
}

/// Fetches `GET {base_url}/models`, with the endpoint's key as a Bearer
/// token, following `has_more` and `last_id` across pages as Anthropic's
/// list does. A provider that pages differently gives its first page.
pub struct Http<K> {
    client: reqwest::Client,
    keys: K,
}

/// How long a server has to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one page of a model list may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a ping may take: a local server may have to load the model
/// first.
const PING_TIMEOUT: Duration = Duration::from_secs(120);

impl<K: Keys + Clone + 'static> Http<K> {
    /// Fetch with `keys`.
    ///
    /// # Panics
    ///
    /// If the TLS backend cannot start, which a build of this crate
    /// does not allow.
    pub fn new(keys: K) -> Self {
        Self {
            client: reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .build()
                .expect("a client with rustls and a timeout builds"),
            keys,
        }
    }

    /// Ask `spec`'s model for one token, to learn whether it answers, and
    /// how long it took. A listed model may still not answer (no access,
    /// not loaded, retired), and only asking tells. This costs a request,
    /// so it is never done for you: call it when the user asks.
    ///
    /// # Errors
    ///
    /// When there is no key, the request fails, or the answer is not a
    /// chat completion.
    pub async fn ping(&self, spec: &ModelSpec) -> Result<Duration, FetchError> {
        let key = key(&self.keys, &spec.endpoint)?;
        let url = spec.endpoint.url("chat/completions");
        let mut request = spec
            .endpoint
            .apply_headers(self.client.post(&url))
            .timeout(PING_TIMEOUT)
            .json(&serde_json::json!({
                "model": spec.model,
                "messages": [{"role": "user", "content": "Say OK."}],
                "max_tokens": 1,
            }));
        if let Some(key) = &key {
            request = request.bearer_auth(key.expose_secret());
        }
        let started = std::time::Instant::now();
        let body = send(request, &url).await?;
        let elapsed = started.elapsed();
        let answer: serde_json::Value =
            serde_json::from_str(&body).map_err(|error| decode(&url, error))?;
        if answer
            .get("choices")
            .is_some_and(serde_json::Value::is_array)
        {
            Ok(elapsed)
        } else {
            Err(FetchError::Decode {
                url,
                detail: "no choices in the answer".to_string(),
            })
        }
    }
}

/// The key `endpoint` needs, from `keys`: `None` if it needs none.
fn key(keys: &impl Keys, endpoint: &Endpoint) -> Result<Option<SecretString>, FetchError> {
    let Some(name) = &endpoint.key_name else {
        return Ok(None);
    };
    keys.key(name)
        .map_err(|error| FetchError::Keychain(format!("{error:#}")))?
        .ok_or_else(|| FetchError::MissingKey(name.clone()))
        .map(Some)
}

/// Send `request` to `url` and give the body of a successful answer.
async fn send(request: reqwest::RequestBuilder, url: &str) -> Result<String, FetchError> {
    let transport = |error: reqwest::Error| FetchError::Transport {
        url: url.to_string(),
        detail: error.without_url().to_string(),
    };
    let response = request.send().await.map_err(transport)?;
    let status = response.status();
    let body = response.text().await.map_err(transport)?;
    if status.is_success() {
        Ok(body)
    } else {
        Err(FetchError::Status {
            url: url.to_string(),
            status: status.as_u16(),
            body: body.chars().take(300).collect(),
        })
    }
}

fn decode(url: &str, error: serde_json::Error) -> FetchError {
    FetchError::Decode {
        url: url.to_string(),
        detail: error.to_string(),
    }
}

/// The most pages one fetch reads: a guard against an endpoint that says
/// it always has more.
const MAX_PAGES: usize = 100;

/// One page of a `/models` list.
#[derive(Deserialize)]
struct Page {
    data: Vec<ModelInfo>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    last_id: Option<String>,
}

impl<K: Keys + Clone + 'static> Fetch for Http<K> {
    fn fetch(&self, endpoint: &Endpoint) -> BoxFuture<'static, Result<Vec<ModelInfo>, FetchError>> {
        let client = self.client.clone();
        let keys = self.keys.clone();
        let endpoint = endpoint.clone();
        Box::pin(async move {
            let key = key(&keys, &endpoint)?;
            let url = endpoint.url("models");
            let mut models = Vec::new();
            let mut after: Option<String> = None;
            for _ in 0..MAX_PAGES {
                let mut request = endpoint.apply_headers(client.get(&url));
                if let Some(key) = &key {
                    request = request.bearer_auth(key.expose_secret());
                }
                if let Some(after) = &after {
                    request = request.query(&[("after_id", after)]);
                }
                let body = send(request.timeout(LIST_TIMEOUT), &url).await?;
                let page: Page =
                    serde_json::from_str(&body).map_err(|error| decode(&url, error))?;
                models.extend(page.data);
                match page.last_id {
                    Some(last) if page.has_more => after = Some(last),
                    _ => return Ok(models),
                }
            }
            Ok(models)
        })
    }
}

/// Every endpoint's model list, shared by everything that picks a model.
///
/// Nothing here blocks. [`Catalog::listing`] answers at once with what is
/// cached; [`Catalog::refresh`] gives a future that fetches a fresh list,
/// to run wherever suits (a background task, another thread); and
/// [`Catalog::watch`] tells a picker when a list changes. Two refreshes of
/// one endpoint at once make one fetch.
///
/// A catalog is cheap to clone, and every clone is the same catalog: it
/// is infrastructure that the UI and the background fetches share, not
/// per-caller state, so it is `Send` and `Sync`.
#[derive(Clone)]
pub struct Catalog(Arc<Inner>);

struct Inner {
    fetch: Box<dyn Fetch>,
    ttl: Duration,
    listings: Mutex<HashMap<Endpoint, watch::Sender<Listing>>>,
}

impl Catalog {
    /// How long a list stays fresh unless a caller says otherwise.
    pub const DEFAULT_TTL: Duration = Duration::from_secs(24 * 60 * 60);

    /// An empty catalog that fetches with `fetch` and counts a list stale
    /// after `ttl`.
    pub fn new(fetch: impl Fetch, ttl: Duration) -> Self {
        Self(Arc::new(Inner {
            fetch: Box::new(fetch),
            ttl,
            listings: Mutex::default(),
        }))
    }

    /// How long a list stays fresh.
    pub fn ttl(&self) -> Duration {
        self.0.ttl
    }

    /// The sender for `endpoint`'s listing, made empty if it is new.
    fn sender(&self, endpoint: &Endpoint) -> watch::Sender<Listing> {
        let endpoint = endpoint.normalized();
        let mut listings = self.0.listings.lock().expect("no panic holds the lock");
        listings
            .entry(endpoint.clone())
            .or_insert_with(|| watch::channel(Listing::empty(endpoint)).0)
            .clone()
    }

    /// What is cached for `endpoint`, now: empty if nothing has been
    /// fetched.
    pub fn listing(&self, endpoint: &Endpoint) -> Listing {
        self.sender(endpoint).borrow().clone()
    }

    /// `endpoint`'s listing, which changes when a refresh starts and
    /// ends.
    pub fn watch(&self, endpoint: &Endpoint) -> watch::Receiver<Listing> {
        self.sender(endpoint).subscribe()
    }

    /// A future that fetches `endpoint`'s list and gives the listing
    /// after. Nothing happens until it is polled, then the listing shows
    /// `refreshing` until the fetch ends, and then a new [`Check`]. If a refresh is under
    /// way already, this one waits for it rather than fetch again. A
    /// refresh dropped before it ends leaves the listing as it was.
    pub fn refresh(&self, endpoint: &Endpoint) -> impl Future<Output = Listing> + Send + use<> {
        let catalog = self.clone();
        let endpoint = endpoint.clone();
        async move { catalog.refreshed(&endpoint).await }
    }

    async fn refreshed(&self, endpoint: &Endpoint) -> Listing {
        let sender = self.sender(endpoint);
        let mut started = false;
        sender.send_if_modified(|listing| {
            started = !listing.refreshing;
            listing.refreshing = true;
            started
        });
        if !started {
            let mut receiver = sender.subscribe();
            let done = receiver.wait_for(|listing| !listing.refreshing).await;
            // The sender lives as long as `sender` does.
            return done.expect("the sender is held here").clone();
        }
        let mut pending = Pending(Some(sender.clone()));
        let endpoint = sender.borrow().endpoint.clone();
        let result = self.0.fetch.fetch(&endpoint).await;
        pending.0 = None;
        let at = SystemTime::now();
        sender.send_modify(|listing| {
            listing.refreshing = false;
            listing.check = Some(Check {
                at,
                outcome: result.map(|models| {
                    listing.models = models.into();
                    listing.fetched_at = Some(at);
                }),
            });
        });
        sender.borrow().clone()
    }

    /// A future that refreshes each of `endpoints` whose list is stale,
    /// all at once, and ends when they are done.
    pub fn refresh_stale(&self, endpoints: &[Endpoint]) -> impl Future<Output = ()> + Send + use<> {
        let now = SystemTime::now();
        let refreshes: Vec<_> = endpoints
            .iter()
            .filter(|endpoint| self.listing(endpoint).is_stale(self.ttl(), now))
            .map(|endpoint| self.refresh(endpoint))
            .collect();
        async move {
            futures::future::join_all(refreshes).await;
        }
    }

    /// Every fetched list, with when it was fetched, for a [`Storage`]
    /// to keep so the next run starts with them. Health is not kept: it
    /// is each run's own.
    ///
    /// [`Storage`]: crate::Storage
    ///
    /// # Panics
    ///
    /// If another thread panicked inside the catalog, which nothing in it
    /// does.
    pub fn snapshot(&self) -> Snapshot {
        let listings = self.0.listings.lock().expect("no panic holds the lock");
        let mut lists: Vec<Saved> = listings
            .values()
            .filter_map(|sender| {
                let listing = sender.borrow();
                Some(Saved {
                    endpoint: listing.endpoint.clone(),
                    fetched_at: listing.fetched_at?,
                    models: listing.models.to_vec(),
                })
            })
            .collect();
        drop(listings);
        lists.sort_by(|a, b| a.endpoint.base_url.cmp(&b.endpoint.base_url));
        Snapshot(lists)
    }

    /// Take in the lists in `snapshot`, made by [`Catalog::snapshot`],
    /// replacing any older ones held for the same endpoints. A list never
    /// replaces a newer one.
    pub fn restore(&self, snapshot: Snapshot) {
        for saved in snapshot.0 {
            let fetched_at = saved.fetched_at;
            self.sender(&saved.endpoint).send_if_modified(|listing| {
                let newer = listing.fetched_at.is_none_or(|held| held < fetched_at);
                if newer {
                    listing.models = saved.models.into();
                    listing.fetched_at = Some(fetched_at);
                }
                newer
            });
        }
    }
}

/// The fetched lists of a [`Catalog`], as [`Catalog::snapshot`] takes them
/// and [`Catalog::restore`] puts them back: what a [`Storage`] keeps
/// between runs. It serializes as a list of endpoints, each with its
/// models and an RFC 3339 `fetched_at`.
///
/// [`Storage`]: crate::Storage
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Snapshot(Vec<Saved>);

impl Snapshot {
    /// Whether the snapshot holds no lists.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A refresh under way. Dropped before it ends, it puts the listing back
/// to idle, so the next refresh fetches.
struct Pending(Option<watch::Sender<Listing>>);

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            sender.send_modify(|listing| listing.refreshing = false);
        }
    }
}

/// One endpoint's list in a saved catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Saved {
    endpoint: Endpoint,
    /// RFC 3339, in UTC.
    #[serde(with = "humantime_serde")]
    fetched_at: SystemTime,
    models: Vec<ModelInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_anthropic_page_says_where_the_next_one_starts() {
        let page: Page = serde_json::from_str(
            r#"{"data": [{"type": "model", "id": "claude-x", "display_name": "Claude X",
                "created_at": "2026-01-01T00:00:00Z"}],
               "has_more": true, "first_id": "claude-x", "last_id": "claude-x"}"#,
        )
        .unwrap();
        assert_eq!(page.data[0].display_name(), "Claude X");
        assert!(page.has_more);
        assert_eq!(page.last_id.as_deref(), Some("claude-x"));
    }

    #[test]
    fn an_openai_list_is_one_page() {
        let page: Page = serde_json::from_str(
            r#"{"object": "list", "data": [{"id": "gpt-x", "object": "model",
                "created": 1686935002, "owned_by": "openai"}]}"#,
        )
        .unwrap();
        assert_eq!(page.data[0].id, "gpt-x");
        assert!(!page.has_more);
    }
}
