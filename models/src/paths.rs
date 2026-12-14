//! Where the settings and the catalog live: one place per user, shared
//! by the CLI and the desktop app.

use std::path::PathBuf;

/// Free Agent's folder in the user's config folder, such as
/// `~/Library/Application Support/free-agent` on macOS or
/// `~/.config/free-agent` on Linux.
pub fn config_folder() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("free-agent"))
}

/// The settings file: the user's endpoints and recent choices.
pub fn settings() -> Option<PathBuf> {
    Some(config_folder()?.join("models.yaml"))
}

/// The catalog cache, in the user's cache folder: safe to delete.
pub fn catalog() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("free-agent").join("catalog.json"))
}
