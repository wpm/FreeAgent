//! Choosing an LLM for an actor.
//!
//! An actor's configuration holds a [`ModelSpec`]: an [`Endpoint`] (an
//! OpenAI-compatible `base_url` and the *name* of its API key, never the
//! key) and a model id. A picker in a UI is one way to produce a
//! `ModelSpec`, a line of YAML another.
//!
//! The rest of the module is what a picker needs:
//!
//! - [`Registry`]: the endpoints to choose from. A built-in set ships in
//!   the source ([`builtin`], from `builtin.yaml`), and the user's
//!   additions, changes and removals are kept apart from it, so an
//!   upgrade that changes the built-in set still reaches the user.
//! - [`Catalog`]: the models each endpoint offers, fetched with
//!   `GET {base_url}/models`. Fetching is slow, so one catalog is shared
//!   by every picker, kept on disk between runs, and refreshed in the
//!   background: a caller gets what is cached at once and is told when a
//!   fresh list arrives.
//! - [`Recent`]: the selections made before, most recent first.
//! - [`Settings`]: the registry's user part and the recent selections,
//!   in one YAML file.
//! - [`secret`]: API keys, in the OS keychain or the environment.
//! - [`paths`]: where the settings and the catalog live, the same for the
//!   CLI and the desktop app.
//!
//! Generation settings, such as temperature and `max_tokens`, are not
//! here: they are how an actor asks, so they belong in its configuration.

mod catalog;
mod endpoint;
pub mod paths;
mod registry;
pub mod secret;
mod settings;

pub use catalog::{Catalog, Check, Fetch, FetchError, Health, Http, Listing, Vetting};
pub use endpoint::{Endpoint, ModelInfo, ModelSpec};
pub use registry::{Entry, Origin, Registry, builtin};
pub use settings::{Recent, Settings};
