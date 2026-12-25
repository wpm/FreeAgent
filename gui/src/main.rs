//! Free Agent on the desktop: the Leptos chatroom (`ui`) in a Tauri window,
//! running any app's configuration natively and showing past runs.
//!
//! The window asks for things by command: [`open`],
//! [`current`], [`set_config`], [`save_config`], [`run`] and
//! [`stop`], and the model picker's commands in [`models`]. A running
//! episode tells the window what happens by event: [`EVENT`] carries each
//! [`Event`] as the log records it, and [`FINISHED`] says the episode has
//! stopped.
//!
//! The configuration and the run on screen come back when the app is opened
//! again (see [`saved`]). Quitting stops a running episode first.
//!
//! Start it with the path of a configuration, or of a run's log, to have
//! that one loaded at once:
//! `free-agent-gui apps/adder/adder.yaml`.

// No console window behind the app on Windows, in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod files;
mod kinds;
mod models;
mod runner;
mod saved;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use free_agent::{Config, Event};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, Wry};
use tauri_plugin_dialog::DialogExt;

use files::{Loaded, Opened};
use models::Models;
use saved::Saved;

/// Each event of the running episode, as an [`Event`].
const EVENT: &str = "episode-event";
/// The episode has stopped, with a [`Finished`].
const FINISHED: &str = "episode-finished";
/// The reader chose Load… from the menu, or pressed its shortcut. The
/// window does what its Load button does.
const LOAD: &str = "menu-load";
/// The reader chose Run or Stop from the menu, or pressed its shortcut.
/// The window does what its Run button does.
const RUN: &str = "menu-run";
/// The reader chose Settings… from the menu, or pressed its shortcut.
const SETTINGS: &str = "menu-settings";

/// How long quitting waits for a running episode to stop.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize)]
struct Finished {
    /// Why the episode failed, if it did.
    error: Option<String>,
    /// Where its JSONL log is, if it ran at all.
    log: Option<PathBuf>,
}

#[derive(Default)]
struct AppState {
    loaded: Mutex<Option<Loaded>>,
    /// The log of the run on screen, if any.
    log: Mutex<Option<PathBuf>>,
    /// The folder of the last file loaded, where the next Load starts.
    folder: Mutex<Option<PathBuf>>,
    /// The running episode, if any, until it has finished.
    running: Mutex<Option<runner::Running>>,
    /// Trouble from before the window opened, for it to show.
    trouble: Mutex<Option<String>>,
    /// Where the state is kept between runs of the app. Locked while it is
    /// written, so the last write has the last change.
    file: Mutex<Option<PathBuf>>,
}

impl AppState {
    /// The state kept in `file` when the app last ran.
    fn restore(file: PathBuf) -> Self {
        let (saved, trouble) = Saved::restore(&file);
        Self {
            loaded: Mutex::new(saved.configuration),
            log: Mutex::new(saved.log),
            folder: Mutex::new(saved.folder),
            running: Mutex::new(None),
            trouble: Mutex::new(trouble),
            file: Mutex::new(Some(file)),
        }
    }

    /// Writes the state to its file. Call it after each change, holding
    /// none of the locks.
    fn keep(&self) {
        let file = self.file.lock().unwrap();
        let Some(file) = file.as_ref() else { return };
        let saved = Saved {
            configuration: self.loaded.lock().unwrap().clone(),
            log: self.log.lock().unwrap().clone(),
            folder: self.folder.lock().unwrap().clone(),
        };
        if let Err(e) = saved.write(file) {
            eprintln!("{e:#}");
        }
    }
}

/// The menu items that change with the state.
struct Items {
    load: MenuItem<Wry>,
    run: MenuItem<Wry>,
}

/// Enables and names the menu items to match the state, as the window does
/// its buttons. Call it after the state changes, holding none of its
/// locks: off the main thread it waits for the main thread.
fn update_menu(app: &AppHandle) {
    let state = app.state::<AppState>();
    let running = state.running.lock().unwrap().is_some();
    let loaded = state.loaded.lock().unwrap().is_some();
    let items = app.state::<Items>();
    // The items fail only when the app is on its way out.
    let _ = items.load.set_enabled(!running);
    let _ = items.run.set_enabled(running || loaded);
    let _ = items.run.set_text(if running { "Stop" } else { "Run" });
}

/// Loads the file at `path`: a configuration, or a run's log, which brings
/// its configuration too. If it cannot be read the state is unchanged.
fn load(path: &Path, state: &AppState) -> Result<Opened, String> {
    refuse_while_running(state)?;
    let opened = files::read(path).map_err(|e| format!("{e:#}"))?;
    *state.loaded.lock().unwrap() = Some(opened.loaded.clone());
    if let Some(run) = &opened.run {
        *state.log.lock().unwrap() = Some(run.log.clone());
    }
    *state.folder.lock().unwrap() = path.parent().map(Path::to_path_buf);
    state.keep();
    Ok(opened)
}

fn refuse_while_running(state: &AppState) -> Result<(), String> {
    if state.running.lock().unwrap().is_some() {
        return Err("An episode is running. Stop it first.".into());
    }
    Ok(())
}

/// Asks for a configuration or a run's log and loads it. `None` if no file
/// was chosen.
#[tauri::command]
async fn open(app: AppHandle, state: State<'_, AppState>) -> Result<Option<Opened>, String> {
    refuse_while_running(&state)?;
    let last = state.folder.lock().unwrap().clone();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Load a configuration or a run log")
        .add_filter(
            "Configurations and run logs",
            &[files::CONFIGURATION, &[files::LOG]].concat(),
        );
    if let Some(folder) = last.filter(|folder| folder.is_dir()).or_else(|| {
        // The first time, the folder that holds the runs' folder.
        std::fs::create_dir_all(runs(&app).ok()?).ok()?;
        documents(&app).ok()
    }) {
        dialog = dialog.set_directory(folder);
    }
    // The dialog blocks until the reader chooses, so keep it off the
    // runtime's worker threads.
    let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    let opened = load(&path, &state)?;
    update_menu(&app);
    Ok(Some(opened))
}

/// The state, for a window that has just opened.
#[derive(Serialize)]
struct Current {
    loaded: Option<Loaded>,
    run: Option<files::Run>,
    /// Whether `run` is still going.
    running: bool,
    /// What went wrong before the window opened, if anything did.
    trouble: Option<String>,
}

/// The configuration and the run on screen now, if any.
#[tauri::command]
fn current(state: State<'_, AppState>) -> Current {
    let running = state.running.lock().unwrap().is_some();
    let log = state.log.lock().unwrap().clone();
    let mut trouble = state.trouble.lock().unwrap().take();
    let run = log.and_then(|log| match files::read(&log) {
        Ok(opened) => opened.run,
        Err(e) => {
            trouble.get_or_insert(format!("{e:#}"));
            None
        }
    });
    Current {
        loaded: state.loaded.lock().unwrap().clone(),
        run,
        running,
        trouble,
    }
}

/// Replaces the loaded configuration with `config`, as edited in the
/// window, for the next run. The file is unchanged.
#[tauri::command]
fn set_config(state: State<'_, AppState>, config: Config) -> Result<(), String> {
    replace(&state, config)
}

fn replace(state: &AppState, config: Config) -> Result<(), String> {
    match state.loaded.lock().unwrap().as_mut() {
        Some(loaded) => {
            loaded.config = config;
            loaded.edited = true;
        }
        None => return Err("Load a configuration first.".into()),
    }
    state.keep();
    Ok(())
}

/// Replaces the loaded configuration with `config` and writes it to its
/// file, as YAML. The file's comments are lost. A configuration from a
/// run's log has no file, so this asks for one, which becomes its own.
/// Returns the configuration as saved, or `None` if no file was chosen.
#[tauri::command]
async fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: Config,
) -> Result<Option<Loaded>, String> {
    let Some(loaded) = state.loaded.lock().unwrap().clone() else {
        return Err("Load a configuration first.".into());
    };
    let path = match loaded.path {
        Some(path) => path,
        None => {
            let mut dialog = app
                .dialog()
                .file()
                .set_title("Save the configuration")
                .set_file_name(format!("{}.yaml", files::stem(&loaded.file)))
                .add_filter("Configurations", files::CONFIGURATION);
            if let Ok(folder) = documents(&app) {
                dialog = dialog.set_directory(folder);
            }
            let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file())
                .await
                .map_err(|e| e.to_string())?;
            match chosen {
                Some(chosen) => chosen.into_path().map_err(|e| e.to_string())?,
                None => return Ok(None),
            }
        }
    };
    let saved = files::save(&path, config).map_err(|e| format!("{e:#}"))?;
    *state.loaded.lock().unwrap() = Some(saved.clone());
    state.keep();
    Ok(Some(saved))
}

/// Starts an episode of the loaded configuration, logging to a new file in
/// the [`runs`] folder. Actors that name no model use the default model,
/// which the logged configuration names.
#[tauri::command]
fn run(
    app: AppHandle,
    state: State<'_, AppState>,
    models: State<'_, Models>,
) -> Result<(), String> {
    let Some(Loaded { config, .. }) = state.loaded.lock().unwrap().clone() else {
        return Err("Load a configuration first.".into());
    };
    let mut running = state.running.lock().unwrap();
    if running.is_some() {
        return Err("An episode is already running.".into());
    }
    let config = runner::complete(config, models.default_model()).map_err(|e| e.to_string())?;
    let log = log_file(&app).map_err(|e| format!("Could not create the log: {e:#}"))?;
    let started_log = log.clone();
    let events = app.clone();
    let finished = app.clone();
    let started = runner::start(
        config,
        log.clone(),
        move |event: &Event| {
            if let Event::Start { .. } = event {
                let state = events.state::<AppState>();
                *state.log.lock().unwrap() = Some(started_log.clone());
                state.keep();
            }
            let _ = events.emit(EVENT, event);
        },
        move |result| {
            // `run` holds the lock until it has put this episode there.
            finished.state::<AppState>().running.lock().unwrap().take();
            update_menu(&finished);
            let error = result.err().map(|e| format!("{e:#}"));
            let log = log.exists().then_some(log);
            let _ = finished.emit(FINISHED, Finished { error, log });
        },
    )
    .map_err(|e| format!("Could not start the episode: {e:#}"))?;
    *running = Some(started);
    drop(running);
    update_menu(&app);
    Ok(())
}

/// Stops the running episode, if there is one. It reports [`FINISHED`] once
/// it has stopped.
#[tauri::command]
fn stop(state: State<'_, AppState>) {
    if let Some(running) = state.running.lock().unwrap().as_mut() {
        running.stop();
    }
}

/// The folder in the reader's documents for what they open and keep.
fn documents(app: &AppHandle) -> tauri::Result<PathBuf> {
    let paths = app.path();
    // A Linux without user folders set up has no documents folder.
    let documents = paths
        .document_dir()
        .or_else(|_| paths.home_dir().map(|home| home.join("Documents")))?;
    Ok(documents.join("Free Agent"))
}

/// The folder that holds every run's log: `Documents/Free Agent/Runs`.
fn runs(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(documents(app)?.join("Runs"))
}

/// A new log file's path, named for the time, in the [`runs`] folder,
/// which is made if need be.
fn log_file(app: &AppHandle) -> anyhow::Result<PathBuf> {
    let dir = runs(app)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    // RFC 3339 has colons, which some file systems refuse.
    let time = humantime::format_rfc3339_millis(SystemTime::now())
        .to_string()
        .replace(':', "-");
    Ok(dir.join(format!("{time}.jsonl")))
}

/// The platform's default menu, plus Load… and Run in the File menu, and
/// Settings… where the platform keeps it, each with a shortcut: Cmd on
/// macOS, Ctrl elsewhere, with O, R or a comma.
fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let settings = MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let separator = PredefinedMenuItem::separator(app)?;
    // Where each platform keeps settings: in the app menu after About on
    // macOS; at the top of the first menu elsewhere (File on Windows,
    // Edit on Linux).
    let position = if cfg!(target_os = "macos") { 2 } else { 0 };
    if let Some(MenuItemKind::Submenu(submenu)) = menu.items()?.into_iter().next() {
        submenu.insert_items(&[&settings, &separator], position)?;
    }
    let load = MenuItem::with_id(app, LOAD, "Load…", true, Some("CmdOrCtrl+O"))?;
    let run = MenuItem::with_id(app, RUN, "Run", false, Some("CmdOrCtrl+R"))?;
    let file = menu.items()?.into_iter().find_map(|item| match item {
        MenuItemKind::Submenu(menu) if menu.text().is_ok_and(|text| text == "File") => Some(menu),
        _ => None,
    });
    match file {
        Some(file) => file.insert_items(&[&load, &run, &PredefinedMenuItem::separator(app)?], 0)?,
        // The default menu on Linux has none.
        None => menu.insert(&Submenu::with_items(app, "File", true, &[&load, &run])?, 0)?,
    }
    app.manage(Items { load, run });
    Ok(menu)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .menu(menu)
        .on_menu_event(|app, event| {
            for id in [LOAD, RUN, SETTINGS] {
                if event.id() == id {
                    let _ = app.emit(id, ());
                }
            }
        })
        .manage(Models::open())
        .setup(|app| {
            let state = AppState::restore(app.path().app_data_dir()?.join("state.json"));
            if let Some(path) = std::env::args_os().nth(1)
                && let Err(e) = load(Path::new(&path), &state)
            {
                *state.trouble.lock().unwrap() = Some(e);
            }
            app.manage(state);
            update_menu(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open,
            current,
            set_config,
            save_config,
            run,
            stop,
            models::endpoints,
            models::models,
            models::default_model,
            models::set_default_model
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Free Agent")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                // Taken first: the episode's own end needs the lock.
                let running = app.state::<AppState>().running.lock().unwrap().take();
                if let Some(running) = running {
                    running.finish(PATIENCE);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_be_loaded_changes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let yaml = folder.path().join("game.yaml");
        std::fs::write(&yaml, "actors: { a: { kind: asker } }").unwrap();
        let state = AppState::default();
        load(&yaml, &state).unwrap();

        let other = tempfile::tempdir().unwrap();
        let bad = other.path().join("bad.jsonl");
        std::fs::write(&bad, "{}\n").unwrap();
        let error = load(&bad, &state).unwrap_err();
        assert!(error.contains("bad.jsonl"), "{error}");
        assert_eq!(
            state.loaded.lock().unwrap().as_ref().unwrap().path,
            Some(yaml)
        );
        assert_eq!(*state.log.lock().unwrap(), None);
        assert_eq!(state.folder.lock().unwrap().as_deref(), Some(folder.path()));
    }

    #[test]
    fn an_edited_prompt_reaches_the_next_run_and_its_log_and_not_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let yaml = folder.path().join("game.yaml");
        let text = "prompts: { rules: Play fair. }\nactors: { a: { kind: adder } }";
        std::fs::write(&yaml, text).unwrap();
        let state = AppState::default();
        let loaded = || state.loaded.lock().unwrap().clone().unwrap();
        load(&yaml, &state).unwrap();
        let mut config = loaded().config;
        let edited = "Play fair.\nAnd have fun.";
        config.prompts.insert("rules".into(), edited.into());
        replace(&state, config).unwrap();

        let log = folder.path().join("run.jsonl");
        let running = runner::start(loaded().config, log.clone(), |_| {}, |_| {}).unwrap();
        running.finish(PATIENCE);
        let run = free_agent::LoggedRun::load(&log).unwrap();
        assert_eq!(run.config.prompts["rules"], edited);
        assert_eq!(std::fs::read_to_string(&yaml).unwrap(), text);
        // A log's configuration shows the prompts its run used.
        load(&log, &state).unwrap();
        assert_eq!(loaded().config.prompts["rules"], edited);
    }

    #[test]
    fn each_change_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let yaml = folder.path().join("game.yaml");
        std::fs::write(&yaml, "actors: { a: { kind: asker } }").unwrap();
        let file = folder.path().join("state.json");
        load(&yaml, &AppState::restore(file.clone())).unwrap();

        let state = AppState::restore(file);
        assert_eq!(
            state.loaded.lock().unwrap().as_ref().unwrap().path,
            Some(yaml)
        );
        assert_eq!(state.folder.lock().unwrap().as_deref(), Some(folder.path()));
        assert_eq!(*state.log.lock().unwrap(), None);
    }
}
