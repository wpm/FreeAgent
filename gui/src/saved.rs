//! What the app remembers when it closes: the loaded configuration, the
//! run on screen and the folder Load last used, in one JSON file.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::defaults;
use crate::files::{self, Loaded, Source};

/// The app's state between runs of the app.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    pub configuration: Option<Loaded>,
    /// The log of the run on screen, if any.
    pub log: Option<PathBuf>,
    /// The folder of the last file loaded.
    pub folder: Option<PathBuf>,
}

impl Saved {
    /// Writes the state to the file at `path`, whole or not at all.
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        let write = || -> anyhow::Result<()> {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            let new = path.with_extension("json.new");
            std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&new, path)?;
            Ok(())
        };
        write().with_context(|| format!("saving the app's state in {}", path.display()))
    }

    /// The state in the file at `path`, brought up to date, and what could
    /// not be restored, for telling the reader. No file is an empty state.
    ///
    /// A configuration without unsaved edits is read again from its own
    /// file, or the app, either of which may have been changed since; if
    /// that fails, the saved copy stands. One with edits gets the game's
    /// rules anew, unless it is a log's, which has those of its run. A run
    /// whose log cannot be read is dropped.
    ///
    /// The reader is told of any trouble only once: a state that cannot be
    /// read is moved to a file beside it, and one that names a lost log is
    /// written again without it.
    pub fn restore(path: &Path) -> (Self, Option<String>) {
        let mut saved = match Self::read(path) {
            Ok(saved) => saved,
            Err(e) => {
                let aside = path.with_extension("unreadable.json");
                let now = match std::fs::rename(path, &aside) {
                    Ok(()) => format!("It is now in {}.", aside.display()),
                    Err(e) => format!("It could not be moved out of the way: {e}"),
                };
                let trouble =
                    format!("What the app had open last time could not be restored. {now} ({e:#})");
                return (Self::default(), Some(trouble));
            }
        };
        if let Some(loaded) = &mut saved.configuration {
            let based_on = loaded.config.based_on.as_deref();
            let default = based_on.and_then(|id| defaults::get(id).ok());
            match (&loaded.source, default) {
                (Source::File(file), _) if !loaded.edited => {
                    if let Ok(opened) = files::read(file) {
                        *loaded = opened.loaded;
                    }
                }
                (Source::Default, Some(default)) if !loaded.edited => loaded.config = default,
                (Source::Default | Source::File(_), Some(default)) => {
                    loaded.config.game_rules = default.game_rules;
                }
                _ => {}
            }
        }
        let mut lost = None;
        if let Some(log) = &saved.log
            && let Err(e) = files::read(log)
        {
            lost = Some(format!("The last run could not be shown: {e:#}"));
            saved.log = None;
            // If this fails, the reader is only told again next time.
            let _ = saved.write(path);
        }
        (saved, lost)
    }

    fn read(path: &Path) -> anyhow::Result<Self> {
        let what = || format!("reading the app's state in {}", path.display());
        match std::fs::read(path) {
            Ok(json) => serde_json::from_slice(&json).with_context(what),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(what),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const YAML: &str = "actors: { b: { kind: asker }, a: { kind: adder } }";
    const LOG: &str = concat!(
        r#"{"time":"2026-12-23T10:00:00Z","run":"00000000-0000-0000-0000-000000000001","event":"start","config":{"actors":{}}}"#,
        "\n"
    );

    /// A folder with a loaded configuration, a log, and the state that
    /// names them both, as saved and not yet written.
    fn setup() -> (tempfile::TempDir, Saved, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let yaml = folder.path().join("game.yaml");
        std::fs::write(&yaml, YAML).unwrap();
        let log = folder.path().join("run.jsonl");
        std::fs::write(&log, LOG).unwrap();
        let saved = Saved {
            configuration: Some(files::read(&yaml).unwrap().loaded),
            log: Some(log),
            folder: Some(folder.path().to_path_buf()),
        };
        // In a folder still to be made.
        let state = folder.path().join("data/state.json");
        (folder, saved, state)
    }

    fn kinds(saved: &Saved) -> Vec<String> {
        let config = &saved.configuration.as_ref().unwrap().config;
        config.actors.values().map(|a| a.kind.clone()).collect()
    }

    #[test]
    fn everything_comes_back() {
        let (_folder, saved, state) = setup();
        saved.write(&state).unwrap();
        // Writing over an earlier state works too.
        saved.write(&state).unwrap();
        let (restored, lost) = Saved::restore(&state);
        assert_eq!(lost, None);
        assert_eq!(restored.log, saved.log);
        assert_eq!(restored.folder, saved.folder);
        assert_eq!(kinds(&restored), ["asker", "adder"]);
        let (was, is) = (
            saved.configuration.unwrap(),
            restored.configuration.unwrap(),
        );
        assert_eq!(is.source, was.source);
    }

    #[test]
    fn a_changed_file_is_read_again_unless_there_are_unsaved_edits() {
        let (folder, mut saved, state) = setup();
        let yaml = folder.path().join("game.yaml");
        std::fs::write(&yaml, "actors: { c: { kind: changed } }").unwrap();
        saved.write(&state).unwrap();
        assert_eq!(kinds(&Saved::restore(&state).0), ["changed"]);

        let loaded = saved.configuration.as_mut().unwrap();
        loaded.edited = true;
        loaded
            .config
            .defaults
            .insert("temperature".into(), json!(0.3));
        saved.write(&state).unwrap();
        let (restored, _) = Saved::restore(&state);
        assert_eq!(kinds(&restored), ["asker", "adder"]);
        let loaded = restored.configuration.unwrap();
        assert!(loaded.edited);
        assert_eq!(loaded.config.defaults["temperature"], json!(0.3));
    }

    #[test]
    fn an_edited_default_keeps_its_edits_and_gets_todays_rules() {
        let (_folder, mut saved, state) = setup();
        let today = defaults::first().unwrap();
        let mut loaded = Loaded::default(today.clone());
        loaded.config.game_rules["rules"] = "Yesterday's.".into();
        loaded.config.prompts["seer"] = "See.".into();
        for edited in [true, false] {
            loaded.edited = edited;
            saved.configuration = Some(loaded.clone());
            saved.write(&state).unwrap();
            let config = Saved::restore(&state).0.configuration.unwrap().config;
            assert_eq!(config.game_rules, today.game_rules);
            assert_eq!(config.prompts["seer"] == "See.", edited);
        }
        loaded.edited = true;
        loaded.source = Source::Log("run.jsonl".into());
        saved.configuration = Some(loaded);
        saved.write(&state).unwrap();
        let config = Saved::restore(&state).0.configuration.unwrap().config;
        assert_eq!(config.game_rules["rules"], "Yesterday's.");
    }

    #[test]
    fn the_saved_copy_stands_in_for_a_missing_or_broken_file() {
        let (folder, saved, state) = setup();
        saved.write(&state).unwrap();
        let yaml = folder.path().join("game.yaml");
        std::fs::write(&yaml, "not: a configuration").unwrap();
        assert_eq!(kinds(&Saved::restore(&state).0), ["asker", "adder"]);
        std::fs::remove_file(&yaml).unwrap();
        assert_eq!(kinds(&Saved::restore(&state).0), ["asker", "adder"]);
    }

    #[test]
    fn a_missing_log_is_no_run_and_says_why() {
        let (_folder, saved, state) = setup();
        saved.write(&state).unwrap();
        std::fs::remove_file(saved.log.unwrap()).unwrap();
        let (restored, lost) = Saved::restore(&state);
        assert_eq!(restored.log, None);
        assert!(lost.unwrap().contains("run.jsonl"));
        assert!(restored.configuration.is_some());

        let (restored, lost) = Saved::restore(&state);
        assert_eq!(lost, None, "said only once");
        assert!(restored.configuration.is_some());
    }

    #[test]
    fn no_state_or_a_broken_one_is_empty() {
        let (folder, ..) = setup();
        let state = folder.path().join("state.json");
        let (restored, lost) = Saved::restore(&state);
        assert!(restored.configuration.is_none() && lost.is_none());
        // As an earlier version wrote it.
        let old = r#"{ "configuration": { "file": "game.yaml" } }"#;
        std::fs::write(&state, old).unwrap();
        let (restored, lost) = Saved::restore(&state);
        assert!(restored.configuration.is_none() && restored.log.is_none());
        assert!(lost.unwrap().contains("state.json"));

        assert_eq!(Saved::restore(&state).1, None, "said only once");
        let aside = folder.path().join("state.unreadable.json");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), old);
    }
}
