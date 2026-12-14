//! Where the [`Settings`] and the catalog's [`Snapshot`] are kept between
//! runs.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Context as _;

use crate::{Settings, Snapshot};

/// Keeps what model discovery remembers between runs: the user's
/// [`Settings`] and a [`Snapshot`] of the catalog's fetched lists.
///
/// [`Files`] keeps them in two files; [`Memory`] keeps them for as long
/// as it lives, for tests and for programs that remember nothing. An
/// application with its own store, such as a database or a settings
/// service, implements this trait over it.
pub trait Storage {
    /// The saved settings, or the defaults when none were saved.
    ///
    /// # Errors
    ///
    /// When the settings cannot be read.
    fn load_settings(&self) -> anyhow::Result<Settings>;

    /// Save `settings`, replacing any saved before.
    ///
    /// # Errors
    ///
    /// When the settings cannot be written.
    fn save_settings(&self, settings: &Settings) -> anyhow::Result<()>;

    /// The saved catalog, or an empty one when none was saved.
    ///
    /// # Errors
    ///
    /// When the catalog cannot be read.
    fn load_catalog(&self) -> anyhow::Result<Snapshot>;

    /// Save `snapshot`, replacing any saved before.
    ///
    /// # Errors
    ///
    /// When the catalog cannot be written.
    fn save_catalog(&self, snapshot: &Snapshot) -> anyhow::Result<()>;
}

/// The settings in a YAML file, for people to read and edit, and the
/// catalog in a JSON file, a cache that is safe to delete. Each file is
/// written whole or not at all, and its folder is made when it is first
/// written. A missing file is the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    settings: PathBuf,
    catalog: PathBuf,
}

impl Files {
    /// The settings in the file at `settings` and the catalog in the file
    /// at `catalog`.
    pub fn new(settings: impl Into<PathBuf>, catalog: impl Into<PathBuf>) -> Self {
        Self {
            settings: settings.into(),
            catalog: catalog.into(),
        }
    }

    /// The usual places for the application named `app`: the settings
    /// in `models.yaml` in its folder in the user's config folder, and
    /// the catalog in `catalog.json` in its folder in the user's cache
    /// folder. On Linux, `Files::for_app("my-app")` uses
    /// `~/.config/my-app/models.yaml` and `~/.cache/my-app/catalog.json`.
    /// `None` on a platform with no such folders.
    pub fn for_app(app: &str) -> Option<Self> {
        Some(Self::new(
            dirs::config_dir()?.join(app).join("models.yaml"),
            dirs::cache_dir()?.join(app).join("catalog.json"),
        ))
    }

    /// The settings file.
    pub fn settings(&self) -> &Path {
        &self.settings
    }

    /// The catalog file.
    pub fn catalog(&self) -> &Path {
        &self.catalog
    }
}

impl Storage for Files {
    fn load_settings(&self) -> anyhow::Result<Settings> {
        match read(&self.settings)? {
            Some(text) => serde_yaml_ng::from_str(&text)
                .with_context(|| format!("reading the settings in {}", self.settings.display())),
            None => Ok(Settings::default()),
        }
    }

    fn save_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        write_atomically(
            &self.settings,
            serde_yaml_ng::to_string(settings)?.as_bytes(),
        )
    }

    fn load_catalog(&self) -> anyhow::Result<Snapshot> {
        match read(&self.catalog)? {
            Some(text) => serde_json::from_str(&text)
                .with_context(|| format!("reading the catalog in {}", self.catalog.display())),
            None => Ok(Snapshot::default()),
        }
    }

    fn save_catalog(&self, snapshot: &Snapshot) -> anyhow::Result<()> {
        write_atomically(&self.catalog, &serde_json::to_vec_pretty(snapshot)?)
    }
}

/// The text of the file at `path`, or `None` when there is no file.
fn read(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

/// Write `bytes` to `path` all at once, through `tempfile`: a crash
/// never leaves half a file.
fn write_atomically(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(folder)
        .and_then(|mut file| file.write_all(bytes).map(|()| file))
        .with_context(|| format!("writing {}", path.display()))?;
    file.flush()?;
    file.persist(path)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Settings and a catalog held in memory, gone when it is dropped.
#[derive(Debug, Default)]
pub struct Memory {
    settings: Mutex<Settings>,
    catalog: Mutex<Snapshot>,
}

impl Storage for Memory {
    fn load_settings(&self) -> anyhow::Result<Settings> {
        Ok(self
            .settings
            .lock()
            .expect("no panic holds the lock")
            .clone())
    }

    fn save_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        *self.settings.lock().expect("no panic holds the lock") = settings.clone();
        Ok(())
    }

    fn load_catalog(&self) -> anyhow::Result<Snapshot> {
        Ok(self
            .catalog
            .lock()
            .expect("no panic holds the lock")
            .clone())
    }

    fn save_catalog(&self, snapshot: &Snapshot) -> anyhow::Result<()> {
        *self.catalog.lock().expect("no panic holds the lock") = snapshot.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Endpoint, ModelSpec};

    fn spec(model: &str) -> ModelSpec {
        ModelSpec {
            endpoint: Endpoint::new("https://api.example.com/v1", None),
            model: model.to_string(),
        }
    }

    #[test]
    fn settings_round_trip_through_their_file() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::new(
            folder.path().join("deeper/models.yaml"),
            folder.path().join("deeper/catalog.json"),
        );
        assert_eq!(files.load_settings().unwrap(), Settings::default());
        assert!(files.load_catalog().unwrap().is_empty());
        let mut settings = Settings::default();
        settings.endpoints.remove("openai");
        settings.recent.remember(spec("a"));
        files.save_settings(&settings).unwrap();
        assert_eq!(files.load_settings().unwrap(), settings);
    }

    #[test]
    fn a_settings_file_that_is_not_settings_is_an_error_naming_it() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::new(
            folder.path().join("models.yaml"),
            folder.path().join("catalog.json"),
        );
        std::fs::write(files.settings(), "recent: 7").unwrap();
        let error = files.load_settings().unwrap_err();
        assert!(format!("{error:#}").contains("models.yaml"), "{error:#}");
        std::fs::write(files.catalog(), "{}").unwrap();
        let error = files.load_catalog().unwrap_err();
        assert!(format!("{error:#}").contains("catalog.json"), "{error:#}");
    }

    #[test]
    fn memory_keeps_what_it_is_given() {
        let memory = Memory::default();
        let mut settings = Settings::default();
        settings.recent.remember(spec("a"));
        memory.save_settings(&settings).unwrap();
        assert_eq!(memory.load_settings().unwrap(), settings);
    }

    #[test]
    fn app_files_are_in_the_apps_own_folders() {
        if let Some(files) = Files::for_app("an-app") {
            assert!(files.settings().ends_with("an-app/models.yaml"));
            assert!(files.catalog().ends_with("an-app/catalog.json"));
        }
    }
}
