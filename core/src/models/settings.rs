//! What the user chose, kept between runs in one YAML file.

use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::models::{ModelSpec, Registry};

/// The user's endpoints and the models they chose before. Only the
/// user's part of the [`Registry`] is saved; the built-in set comes from
/// the source.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub endpoints: Registry,
    #[serde(default)]
    pub recent: Recent,
}

impl Settings {
    /// The settings in the file at `path`: the defaults, if there is no
    /// file yet.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not settings.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_yaml_ng::from_str(&text)
                .with_context(|| format!("reading the settings in {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Write the settings to `path`, making its folder if need be.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        write_atomically(path, serde_yaml_ng::to_string(self)?.as_bytes())
    }
}

/// Write `bytes` to `path` all at once, through `tempfile`: a crash
/// never leaves half a file.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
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

/// The models chosen before, most recent first, each once.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recent(Vec<ModelSpec>);

impl Recent {
    /// How many selections are remembered.
    pub const LIMIT: usize = 10;

    /// Remember that `spec` was chosen: it comes first, and the oldest
    /// beyond [`Recent::LIMIT`] is forgotten.
    pub fn remember(&mut self, spec: ModelSpec) {
        self.0.retain(|seen| *seen != spec);
        self.0.insert(0, spec);
        self.0.truncate(Self::LIMIT);
    }

    /// The last model chosen, if any: a picker's starting point.
    pub fn last(&self) -> Option<&ModelSpec> {
        self.0.first()
    }

    /// Every remembered model, most recent first.
    pub fn iter(&self) -> impl Iterator<Item = &ModelSpec> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Endpoint;

    fn spec(model: &str) -> ModelSpec {
        ModelSpec {
            endpoint: Endpoint::new("https://api.example.com/v1", None),
            model: model.to_string(),
        }
    }

    #[test]
    fn the_most_recent_choice_comes_first_and_each_comes_once() {
        let mut recent = Recent::default();
        assert_eq!(recent.last(), None);
        recent.remember(spec("a"));
        recent.remember(spec("b"));
        recent.remember(spec("a"));
        let models: Vec<_> = recent.iter().map(|s| s.model.as_str()).collect();
        assert_eq!(models, ["a", "b"]);
        assert_eq!(recent.last(), Some(&spec("a")));
    }

    #[test]
    fn only_the_latest_choices_are_remembered() {
        let mut recent = Recent::default();
        for n in 0..Recent::LIMIT + 3 {
            recent.remember(spec(&n.to_string()));
        }
        assert_eq!(recent.iter().count(), Recent::LIMIT);
        assert_eq!(recent.iter().last().unwrap().model, "3");
    }

    #[test]
    fn settings_round_trip_through_their_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deeper/models.yaml");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        let mut settings = Settings::default();
        settings.endpoints.remove("openai");
        settings.recent.remember(spec("a"));
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn a_settings_file_that_is_not_settings_is_an_error_naming_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("models.yaml");
        std::fs::write(&path, "recent: 7").unwrap();
        let error = Settings::load(&path).unwrap_err();
        assert!(format!("{error:#}").contains("models.yaml"), "{error:#}");
    }
}
