//! The two kinds of file the app loads: a configuration, in YAML, and the
//! JSONL log of a past run.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use free_agent::{Config, Event, LoggedRun};
use serde::{Deserialize, Serialize};

use crate::kinds;

/// The extensions of configuration files.
pub const CONFIGURATION: &[&str] = &["yaml", "yml"];
/// The extension of run logs.
pub const LOG: &str = "jsonl";

/// The configuration the app runs, and the file it came from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Loaded {
    /// The file's name, for showing.
    pub file: String,
    /// The configuration's own YAML file, for saving it. `None` when it
    /// came from a run's log, which must not be written over.
    pub path: Option<PathBuf>,
    pub config: Config,
    /// Whether the configuration has edits its file lacks.
    pub edited: bool,
}

/// A run read from its log.
#[derive(Clone, Debug, Serialize)]
pub struct Run {
    pub log: PathBuf,
    /// Every event, from its start, which holds its configuration.
    pub events: Vec<Event>,
}

/// What a file holds: a configuration, and the run it came from if the
/// file is a log.
#[derive(Clone, Debug, Serialize)]
pub struct Opened {
    pub loaded: Loaded,
    pub run: Option<Run>,
}

/// Whether `path` has one of the `extensions`, in either case.
pub fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The name of the file at `path`, for showing.
pub fn name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The file name `file` without its extension.
pub fn stem(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// Writes `config` to the file at `path` as YAML, and gives it as loaded
/// from there. Only a YAML file is written, so never a run's log.
pub fn save(path: &Path, config: Config) -> anyhow::Result<Loaded> {
    if !has_extension(path, CONFIGURATION) {
        bail!("Give the configuration a file name that ends in .yaml");
    }
    let yaml = serde_yaml_ng::to_string(&config)?;
    std::fs::write(path, yaml).with_context(|| format!("writing {}", path.display()))?;
    Ok(Loaded {
        file: name(path),
        path: Some(path.to_path_buf()),
        config,
        edited: false,
    })
}

/// Reads the file at `path`, whichever kind its extension says it is. The
/// error names the file and says what is wrong with it, such as a role that
/// the configuration's game does not have.
pub fn read(path: &Path) -> anyhow::Result<Opened> {
    let opened = parse(path)?;
    kinds::check(&opened.loaded.config).with_context(|| path.display().to_string())?;
    Ok(opened)
}

fn parse(path: &Path) -> anyhow::Result<Opened> {
    if has_extension(path, CONFIGURATION) {
        let loaded = Loaded {
            file: name(path),
            path: Some(path.to_path_buf()),
            config: Config::load(path)?,
            edited: false,
        };
        Ok(Opened { loaded, run: None })
    } else if has_extension(path, &[LOG]) {
        let LoggedRun { config, events, .. } = LoggedRun::load(path)?;
        Ok(Opened {
            loaded: Loaded {
                file: name(path),
                path: None,
                config,
                edited: false,
            },
            run: Some(Run {
                log: path.to_path_buf(),
                events,
            }),
        })
    } else {
        bail!(
            "{} is neither a configuration (.yaml) nor a run log (.jsonl)",
            path.display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG_TEXT: &str = concat!(
        r#"{"time":"2026-12-23T10:00:00Z","run":"00000000-0000-0000-0000-000000000001","event":"start","config":{"actors":{"a":{"kind":"asker"}}}}"#,
        "\n",
        r#"{"time":"2026-12-23T10:00:01Z","run":"00000000-0000-0000-0000-000000000001","event":"stop"}"#,
        "\n"
    );

    #[test]
    fn a_configuration_keeps_its_file_and_a_log_brings_its_run() {
        let folder = tempfile::tempdir().unwrap();
        let yaml = folder.path().join("game.YAML");
        std::fs::write(&yaml, "actors: { a: { kind: asker } }").unwrap();
        let opened = read(&yaml).unwrap();
        assert_eq!(opened.loaded.file, "game.YAML");
        assert_eq!(opened.loaded.path, Some(yaml));
        assert!(opened.run.is_none());

        let log = folder.path().join("run.jsonl");
        std::fs::write(&log, LOG_TEXT).unwrap();
        let opened = read(&log).unwrap();
        assert_eq!(opened.loaded.file, "run.jsonl");
        assert_eq!(opened.loaded.path, None, "Save must not write over the log");
        assert_eq!(opened.loaded.config.actors["a"].kind, "asker");
        let run = opened.run.unwrap();
        assert_eq!((run.log, run.events.len()), (log, 2));
    }

    #[test]
    fn saving_a_log_s_configuration_leaves_the_log_alone() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("run.jsonl");
        std::fs::write(&log, LOG_TEXT).unwrap();
        let config = read(&log).unwrap().loaded.config;
        assert!(save(&log, config.clone()).is_err());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), LOG_TEXT);

        let yaml = folder.path().join(format!("{}.yaml", stem("run.jsonl")));
        let saved = save(&yaml, config).unwrap();
        assert_eq!(
            (saved.file.as_str(), &saved.path),
            ("run.yaml", &Some(yaml.clone()))
        );
        assert_eq!(read(&yaml).unwrap().loaded.config.actors["a"].kind, "asker");
    }

    #[test]
    fn a_prompt_of_several_lines_is_saved_as_a_block_and_loads_unchanged() {
        let text = "You are a wolf. \u{2014} Don't say so.\n\n- Talk: first.\n  Then vote.\n";
        let folder = tempfile::tempdir().unwrap();
        for text in [text, text.trim_end()] {
            let mut config = Config::from_yaml("actors: { a: { kind: asker } }").unwrap();
            config.prompts.insert("wolf".into(), text.into());
            let yaml = folder.path().join("game.yaml");
            save(&yaml, config).unwrap();
            let written = std::fs::read_to_string(&yaml).unwrap();
            assert!(
                written
                    .contains("    You are a wolf. \u{2014} Don't say so.\n\n    - Talk: first.\n"),
                "{written}"
            );
            assert_eq!(read(&yaml).unwrap().loaded.config.prompts["wolf"], text);
        }
    }

    #[test]
    fn other_files_are_refused_by_name() {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in [
            ("compose.yaml", "services: { web: { image: nginx } }"),
            ("list.yml", "- 1\n- 2"),
            ("empty.yaml", ""),
            ("data.jsonl", "{\"prompt\": \"hi\"}\n"),
            ("empty.jsonl", ""),
            ("config-as-log.jsonl", "actors: { a: { kind: asker } }"),
            ("notes.txt", "actors: { a: { kind: asker } }"),
            (
                "avalon.yaml",
                "players: { count: 2, kind: random, roles: { merlin: {} } }\nactors: { e: { kind: werewolf } }",
            ),
        ] {
            let path = folder.path().join(name);
            std::fs::write(&path, text).unwrap();
            let error = format!("{:#}", read(&path).unwrap_err());
            assert!(error.contains(name), "{error}");
        }
        assert!(read(&folder.path().join("missing.yaml")).is_err());
    }
}
