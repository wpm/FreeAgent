//! Free Agent's wiring for [`model_discovery`], which chooses an LLM for
//! an actor: where Free Agent keeps its settings and catalog, and which
//! keychain service holds its API keys. The desktop app uses these, and
//! the `model-discovery` CLI does when given `--app free-agent --service
//! io.github.wpm.free-agent`, so they share one set of endpoints, recent
//! choices and keys.

use model_discovery::Files;
#[cfg(feature = "os-keychain")]
use model_discovery::secret::{
    Keychain,
    os::{self, Os},
};

/// The folder name Free Agent uses in the user's config and cache
/// folders.
pub const APP: &str = "free-agent";

/// The keychain service Free Agent's API keys are stored under: the app's
/// identifier, as in `gui/tauri.conf.json`.
pub const KEYCHAIN_SERVICE: &str = "io.github.wpm.free-agent";

/// Where Free Agent keeps its model settings and catalog:
/// `<config dir>/free-agent/models.yaml` and
/// `<cache dir>/free-agent/catalog.json`. `None` on a platform with no
/// such folders.
pub fn storage() -> Option<Files> {
    Files::for_app(APP)
}

/// Free Agent's API keys: the OS keychain, then the environment.
///
/// Every call shares one [`Os`] store for the whole process, so each key
/// is read from the OS keychain at most once per run however many actors,
/// catalog refreshes and model checks need it. On macOS that is at most
/// one password prompt per key per run.
#[cfg(feature = "os-keychain")]
pub fn keychain() -> Keychain<Os> {
    static KEYCHAIN: std::sync::OnceLock<Keychain<Os>> = std::sync::OnceLock::new();
    KEYCHAIN
        .get_or_init(|| os::keychain(KEYCHAIN_SERVICE))
        .clone()
}
