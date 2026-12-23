//! Free Agent on the desktop: the Leptos chatroom (`ui`) in a Tauri window,
//! running any app's configuration natively.
//!
//! The window asks for things by command: [`open_config`],
//! [`current_config`], [`set_config`], [`save_config`], [`run`] and
//! [`stop`], and the model picker's commands in [`models`]. A running
//! episode tells the window what happens by event: [`EVENT`] carries each
//! [`Event`] as the log records it, and [`FINISHED`] says the episode has
//! stopped.
//!
//! Start it with a configuration's path to have that one loaded at once:
//! `free-agent-gui apps/adder/adder.yaml`.

// No console window behind the app on Windows, in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod kinds;
mod models;
mod runner;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::Context as _;
use free_agent::{Config, Event};
use serde::Serialize;
use tauri::menu::{Menu, MenuItem, MenuItemKind, PredefinedMenuItem};
use tauri::{AppHandle, Emitter, Manager, State, Wry};
use tauri_plugin_dialog::DialogExt;

use models::Models;

/// Each event of the running episode, as an [`Event`].
const EVENT: &str = "episode-event";
/// The episode has stopped, with a [`Finished`].
const FINISHED: &str = "episode-finished";
/// The reader chose Settings… from the menu, or pressed its shortcut.
const OPEN_PROPERTIES: &str = "open-properties";

/// The configuration the app runs, and the file it came from.
#[derive(Clone, Serialize)]
struct Loaded {
    /// The file's name, for showing.
    file: String,
    /// The file, which [`save_config`] writes.
    #[serde(skip)]
    path: PathBuf,
    config: Config,
}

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
    /// The running episode, if any, with its number. The number keeps an
    /// old episode that finishes late from clearing a newer one.
    running: Mutex<Option<(u64, runner::Running)>>,
    episodes: Mutex<u64>,
}

fn load(path: &Path, state: &AppState) -> Result<Loaded, String> {
    let config = Config::load(path).map_err(|e| format!("{e:#}"))?;
    let file = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let loaded = Loaded {
        file,
        path: path.to_path_buf(),
        config,
    };
    *state.loaded.lock().unwrap() = Some(loaded.clone());
    Ok(loaded)
}

/// Asks for a configuration file and loads it. `None` if no file was chosen.
#[tauri::command]
async fn open_config(app: AppHandle, state: State<'_, AppState>) -> Result<Option<Loaded>, String> {
    let dialog = app
        .dialog()
        .file()
        .set_title("Load configuration")
        .add_filter("YAML", &["yaml", "yml"]);
    // The dialog blocks until the reader chooses, so keep it off the
    // runtime's worker threads.
    let chosen = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    load(&path, &state).map(Some)
}

/// The configuration loaded now, if any.
#[tauri::command]
fn current_config(state: State<'_, AppState>) -> Option<Loaded> {
    state.loaded.lock().unwrap().clone()
}

/// Replaces the loaded configuration with `config`, as edited in the
/// window, for the next run. The file is unchanged.
#[tauri::command]
fn set_config(state: State<'_, AppState>, config: Config) -> Result<(), String> {
    match state.loaded.lock().unwrap().as_mut() {
        Some(loaded) => {
            loaded.config = config;
            Ok(())
        }
        None => Err("Load a configuration first.".into()),
    }
}

/// Replaces the loaded configuration with `config` and writes it to its
/// file, as YAML. The file's comments are lost.
#[tauri::command]
fn save_config(state: State<'_, AppState>, config: Config) -> Result<(), String> {
    let mut loaded = state.loaded.lock().unwrap();
    let Some(loaded) = loaded.as_mut() else {
        return Err("Load a configuration first.".into());
    };
    let yaml = serde_yaml_ng::to_string(&config).map_err(|e| e.to_string())?;
    std::fs::write(&loaded.path, yaml)
        .map_err(|e| format!("Could not write {}: {e}", loaded.path.display()))?;
    loaded.config = config;
    Ok(())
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
    let episode = {
        let mut episodes = state.episodes.lock().unwrap();
        *episodes += 1;
        *episodes
    };
    let events = app.clone();
    let started = runner::start(
        config,
        log.clone(),
        move |event: &Event| {
            let _ = events.emit(EVENT, event);
        },
        move |result| {
            let state = app.state::<AppState>();
            let mut running = state.running.lock().unwrap();
            if running.as_ref().is_some_and(|(n, _)| *n == episode) {
                running.take();
            }
            drop(running);
            let error = result.err().map(|e| format!("{e:#}"));
            let log = log.exists().then_some(log);
            let _ = app.emit(FINISHED, Finished { error, log });
        },
    )
    .map_err(|e| format!("Could not start the episode: {e:#}"))?;
    *running = Some((episode, started));
    Ok(())
}

/// Stops the running episode, if there is one. It reports [`FINISHED`] once
/// it has stopped.
#[tauri::command]
fn stop(state: State<'_, AppState>) {
    if let Some((_, running)) = state.running.lock().unwrap().take() {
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

/// The platform's default menu, plus Settings… under the shortcut that is
/// standard for it: Cmd+, on macOS, Ctrl+, elsewhere.
fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let settings = MenuItem::with_id(app, OPEN_PROPERTIES, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let separator = PredefinedMenuItem::separator(app)?;
    // Where each platform keeps settings: in the app menu after About on
    // macOS; at the top of the first menu elsewhere (File on Windows,
    // Edit on Linux).
    let position = if cfg!(target_os = "macos") { 2 } else { 0 };
    if let Some(MenuItemKind::Submenu(submenu)) = menu.items()?.into_iter().next() {
        submenu.insert_items(&[&settings, &separator], position)?;
    }
    Ok(menu)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .menu(menu)
        .on_menu_event(|app, event| {
            if event.id() == OPEN_PROPERTIES {
                let _ = app.emit(OPEN_PROPERTIES, ());
            }
        })
        .manage(AppState::default())
        .manage(Models::open())
        .setup(|app| {
            if let Some(path) = std::env::args_os().nth(1)
                && let Err(e) = load(Path::new(&path), &app.state::<AppState>())
            {
                eprintln!("{e}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_config,
            current_config,
            set_config,
            save_config,
            run,
            stop,
            models::endpoints,
            models::models,
            models::default_model,
            models::set_default_model
        ])
        .run(tauri::generate_context!())
        .expect("error while running Free Agent");
}
