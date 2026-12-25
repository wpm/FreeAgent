//! Runs one episode natively, on a thread of its own.
//!
//! Actors are not `Send`, so an episode cannot move between threads: it is
//! built and run on one dedicated thread with its own single-threaded
//! runtime, exactly as the CLI runs it. The window hears about it through
//! callbacks.

use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Context as _;
use free_agent::{Config, Episode, Event};
use model_discovery::ModelSpec;
use serde_json::Value;
use tokio::sync::oneshot;

use crate::kinds::build;

/// A running episode. Dropping it, or calling [`stop`](Self::stop), stops
/// the episode.
pub struct Running {
    stop: Option<oneshot::Sender<()>>,
    /// Told once the episode has stopped and its log is complete.
    stopped: mpsc::Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Stops the episode, returning at once. `on_finish` still runs.
    pub fn stop(&mut self) {
        self.stop.take();
    }

    /// Stops the episode and waits until its log is complete, but no longer
    /// than `patience`. It does not wait for `on_finish`.
    pub fn finish(mut self, patience: Duration) {
        self.stop();
        // An error is the thread gone or too slow: nothing more to wait for.
        let _ = self.stopped.recv_timeout(patience);
    }

    /// Waits for the episode to stop by itself. For tests.
    #[cfg(test)]
    fn join(mut self) {
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Dropping the sender is what stops the run.
        self.stop.take();
        self.thread.take();
    }
}

/// `config`, complete enough to run on its own: when its defaults name no
/// model, they name `default_model`.
pub fn complete(
    mut config: Config,
    default_model: Option<ModelSpec>,
) -> serde_json::Result<Config> {
    if let Some(model) = default_model
        && config.defaults.get("model").is_none_or(Value::is_null)
    {
        config
            .defaults
            .insert("model".into(), serde_json::to_value(model)?);
    }
    Ok(config)
}

/// Starts an episode of `config` that logs to a new file at `log`.
/// `on_event` sees every event as it happens; `on_finish` gets the run's
/// result once it has stopped and its log is complete. An episode whose
/// actors cannot be built leaves no log file.
pub fn start(
    config: Config,
    log: PathBuf,
    on_event: impl Fn(&Event) + Send + 'static,
    on_finish: impl FnOnce(anyhow::Result<()>) + Send + 'static,
) -> anyhow::Result<Running> {
    let file = File::create_new(&log).with_context(|| format!("creating {}", log.display()))?;
    let (stop, stopped) = oneshot::channel::<()>();
    let (done, all_logged) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("episode".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| {
                    runtime.block_on(async {
                        let mut episode =
                            Episode::from_config(&config, build, file).inspect_err(|_| {
                                // Nothing ran, so there is nothing to keep.
                                let _ = std::fs::remove_file(&log);
                            })?;
                        episode.observe(on_event);
                        episode
                            .start(async {
                                // A stop, or the sender dropped, ends the run.
                                let _ = stopped.await;
                            })
                            .await
                    })
                });
            // Nobody may be waiting.
            let _ = done.send(());
            on_finish(result);
        })
        .context("starting the episode's thread")?;
    Ok(Running {
        stop: Some(stop),
        stopped: all_logged,
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use free_agent::LoggedRun;
    use model_discovery::Endpoint;

    use super::*;

    const ARITHMETIC: &str = include_str!("../../apps/adder/adder.yaml");

    #[test]
    fn runs_an_episode_and_reports_it() {
        let config = Config::from_yaml(ARITHMETIC).unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let finished = Arc::new(Mutex::new(None));
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("run.jsonl");
        let running = start(
            config.clone(),
            log.clone(),
            {
                let shown = shown.clone();
                move |event| shown.lock().unwrap().push(event.clone())
            },
            {
                let finished = finished.clone();
                move |result| *finished.lock().unwrap() = Some(result.is_ok())
            },
        )
        .unwrap();
        running.join();

        let shown = shown.lock().unwrap();
        let sent: Vec<String> = shown
            .iter()
            .filter_map(|event| match event {
                Event::Send { message, .. } => Some(message.to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            [
                r#"asker (thought): {"to":"adder","numbers":[2,3]}"#,
                "asker → adder: [2,3]",
                "adder → asker: 5",
            ]
        );
        assert_eq!(*finished.lock().unwrap(), Some(true));

        // The log holds what the window was told, and the configuration.
        let logged = LoggedRun::load(&log).unwrap();
        assert_eq!(
            serde_json::to_value(&logged.events).unwrap(),
            serde_json::to_value(&*shown).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&logged.config).unwrap(),
            serde_json::to_value(&config).unwrap()
        );
    }

    #[test]
    fn finishing_an_episode_completes_its_log() {
        // An actor with nothing to do: the episode ends only when stopped.
        let config = Config::from_yaml("actors: { a: { kind: adder } }").unwrap();
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("run.jsonl");
        // As when the app quits, reporting the end never gets anywhere.
        let (_hold, held) = mpsc::channel::<()>();
        let running = start(
            config,
            log.clone(),
            |_| {},
            move |_| {
                let _ = held.recv();
            },
        )
        .unwrap();
        running.finish(Duration::from_secs(60));
        assert!(matches!(
            LoggedRun::load(&log).unwrap().events[..],
            [Event::Start { .. }, Event::Stop { by: None }]
        ));
    }

    #[test]
    fn an_episode_that_cannot_be_built_leaves_no_log() {
        let config = Config::from_yaml("actors: { a: { kind: nope } }").unwrap();
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("run.jsonl");
        let error = Arc::new(Mutex::new(None));
        let running = start(config, log.clone(), |_| {}, {
            let error = error.clone();
            move |result| *error.lock().unwrap() = result.err()
        })
        .unwrap();
        running.join();
        let error = format!("{:#}", error.lock().unwrap().take().unwrap());
        assert!(error.contains("nope"), "{error}");
        assert!(!log.exists());
    }

    #[test]
    fn the_default_model_is_the_last_resort() {
        let model = |name: &str| ModelSpec {
            endpoint: Endpoint::new("http://localhost:11434/v1", None),
            model: name.into(),
        };
        let named = |yaml: &str| {
            let config = Config::from_yaml(yaml).unwrap();
            let config = complete(config, Some(model("default"))).unwrap();
            config.settings("a").unwrap()["model"]["model"].clone()
        };
        assert_eq!(named("actors: { a: { kind: llm } }"), "default");
        assert_eq!(
            named("defaults: { model: { model: d } }\nactors: { a: { kind: llm } }"),
            "d"
        );
        assert_eq!(
            named("actors: { a: { kind: llm, model: { model: own } } }"),
            "own"
        );
        let config = Config::from_yaml("actors: { a: { kind: llm } }").unwrap();
        assert!(complete(config, None).unwrap().defaults.is_empty());
    }
}
