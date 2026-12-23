//! Runs one episode natively, on a thread of its own.
//!
//! Actors are not `Send`, so an episode cannot move between threads: it is
//! built and run on one dedicated thread with its own single-threaded
//! runtime, exactly as the CLI runs it. The window hears about it through
//! callbacks.

use std::io::Write;
use std::thread::JoinHandle;

use free_agent::{Config, Environment, Event};
use model_discovery::ModelSpec;
use tokio::sync::oneshot;

use crate::kinds::build;

/// A running episode. Dropping it, or calling [`stop`](Self::stop), stops
/// the episode.
pub struct Running {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Running {
    /// Stops the episode, returning at once. `on_finish` still runs.
    pub fn stop(mut self) {
        self.stop.take();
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

/// Starts an episode of `config` that logs to `log`. Actors that name no
/// model, nor find one in the defaults, use `default_model`. `on_event`
/// sees every event as it happens; `on_finish` gets the run's result once
/// it has stopped and its log is flushed.
pub fn start(
    config: Config,
    default_model: Option<ModelSpec>,
    log: impl Write + Send + 'static,
    on_event: impl Fn(&Event) + Send + 'static,
    on_finish: impl FnOnce(anyhow::Result<()>) + Send + 'static,
) -> std::io::Result<Running> {
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("episode".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| {
                    runtime.block_on(async {
                        let mut env = Environment::from_config(
                            &config,
                            |spec| build(spec, default_model.as_ref()),
                            log,
                        )?;
                        env.observe(on_event);
                        env.start(async {
                            // A stop, or the sender dropped, ends the run.
                            let _ = stopped.await;
                        })
                        .await
                    })
                });
            on_finish(result);
        })?;
    Ok(Running {
        stop: Some(stop),
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const ARITHMETIC: &str = include_str!("../../apps/adder/adder.yaml");

    #[test]
    fn runs_an_episode_and_reports_it() {
        let config = Config::from_yaml(ARITHMETIC).unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let finished = Arc::new(Mutex::new(None));
        let log = tempfile::NamedTempFile::new().unwrap();
        let running = start(
            config,
            None,
            log.reopen().unwrap(),
            {
                let shown = shown.clone();
                move |event| {
                    if let Event::Send { message, .. } = event {
                        shown.lock().unwrap().push(message.to_string());
                    }
                }
            },
            {
                let finished = finished.clone();
                move |result| *finished.lock().unwrap() = Some(result.is_ok())
            },
        )
        .unwrap();
        running.join();

        assert_eq!(
            *shown.lock().unwrap(),
            [
                r#"asker (thought): {"to":"adder","numbers":[2,3]}"#,
                "asker → adder: [2,3]",
                "adder → asker: 5",
            ]
        );
        assert_eq!(*finished.lock().unwrap(), Some(true));
        let written = std::fs::read_to_string(log.path()).unwrap();
        assert!(
            written
                .lines()
                .last()
                .unwrap()
                .contains(r#""event":"stop""#)
        );
    }
}
