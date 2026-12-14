//! Find the models that OpenAI-compatible LLM endpoints offer, and
//! remember which one the user chose.
//!
//! This is the part of a model picker below the UI. A picker shows a list
//! of endpoints, the models the chosen endpoint offers, and details of
//! the chosen model; what it produces is a [`ModelSpec`]: an [`Endpoint`]
//! (an OpenAI-compatible `base_url` and the *name* of its API key, never
//! the key) and a model id, ready to be written to a configuration file.
//!
//! - [`Registry`]: the endpoints to choose from. A built-in set ships with
//!   the crate ([`builtin`]), and the user's additions, changes and
//!   removals are kept apart from it, so a release that changes the
//!   built-in set still reaches the user.
//! - [`Catalog`]: the models each endpoint offers, fetched with
//!   `GET {base_url}/models`. Fetching is slow, so one catalog is shared
//!   by every picker, kept between runs, and refreshed in the background:
//!   a caller gets what is cached at once and is told when a fresh list
//!   arrives. Each fetch also says how the endpoint is doing ([`Health`]).
//! - [`Recent`]: the models chosen before, most recent first.
//! - [`Settings`]: the registry's user part and the recent choices.
//! - [`Storage`]: where the settings and the catalog are kept between
//!   runs: in [`Files`], in [`Memory`], or in a store of your own.
//! - [`secret`]: API keys, in the OS keychain or the environment.
//! - [`ModelDiscovery`]: all of these together.
//!
//! Generation settings, such as temperature and `max_tokens`, are not
//! here: they are how a caller asks a model, not which model it asks.
//!
//! # Example
//!
//! ```no_run
//! use model_discovery::{Catalog, Files, Health, Http, ModelDiscovery, secret};
//!
//! # async fn example() -> anyhow::Result<()> {
//! // Keys from the OS keychain under this app's name, then the environment.
//! let keys = secret::os::keychain("com.example.my-app");
//! let catalog = Catalog::new(Http::new(keys), Catalog::DEFAULT_TTL);
//! let discovery = ModelDiscovery::open(Files::for_app("my-app").unwrap(), catalog)?;
//!
//! // Refresh every endpoint whose cached list is old, all at once.
//! let endpoints: Vec<_> = discovery
//!     .settings()
//!     .endpoints
//!     .entries()
//!     .map(|entry| entry.endpoint.clone())
//!     .collect();
//! discovery.catalog().refresh_stale(&endpoints).await;
//! discovery.save_catalog()?;
//!
//! for entry in discovery.settings().endpoints.entries() {
//!     let listing = discovery.catalog().listing(entry.endpoint);
//!     match listing.health() {
//!         Health::Healthy => println!("{}: {} models", entry.name, listing.models.len()),
//!         health => println!("{}: {health:?}", entry.name),
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Features
//!
//! - `os-keychain` (default): keys in the OS credential store, through
//!   [`keyring`](https://docs.rs/keyring) ([`secret::os`]). Without it,
//!   keys come from the environment alone.
//! - `cli`: the `model-discovery` command line program, which lists,
//!   checks, pings and chooses models from a terminal.

#![warn(missing_docs)]

mod catalog;
mod discovery;
mod endpoint;
mod registry;
pub mod secret;
mod settings;
mod storage;

pub use catalog::{Catalog, Check, Fetch, FetchError, Health, Http, Listing, Snapshot, Vetting};
pub use discovery::ModelDiscovery;
pub use endpoint::{Endpoint, ModelInfo, ModelSpec};
pub use registry::{Entry, Origin, Registry, builtin};
pub use settings::{Recent, Settings};
pub use storage::{Files, Memory, Storage};

/// The README's example, compiled as a test.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
