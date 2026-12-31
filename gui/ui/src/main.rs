//! The front end of the Free Agent desktop app: a chatroom that shows every
//! message the actors send.
//!
//! Load a configuration (the same YAML file the command line program reads)
//! and run an episode, or load the log of a past one. The actors run natively, in the desktop app; this
//! page asks it for things by command and hears what happens by event (see
//! [`tauri`]).

mod icons;
mod keyboard;
mod layout;
mod picker;
mod progress;
mod properties;
mod target;
mod tauri;
mod transcript;

use std::collections::BTreeMap;
use std::time::Duration;

use free_agent_types::{Config, Event};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_rich_chat::{Look, Names, Position, RichChatStyle, RichText, Transcript};
use serde::Deserialize;

use icons::IconButton;
use layout::{PALETTE, Placement, Side, started};
use picker::{Catalog, ModelSpec};
use progress::Progress;
use properties::{Properties, Settings};
use transcript::{ANNOUNCE, Entry, NOTICE, Teller, entries};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

/// The configuration the app runs, and where it came from.
#[derive(Clone, Deserialize)]
pub struct Loaded {
    source: Source,
    /// The configuration.
    pub config: Config,
    /// Whether the configuration has edits its source lacks.
    pub edited: bool,
}

/// Where a configuration came from, with the path of a file.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    /// It comes with the app.
    Default,
    File(String),
    Log(String),
}

/// A configuration that comes with the app.
#[derive(Clone, Deserialize)]
pub struct Default {
    /// What a configuration made from it has as its `based_on`.
    pub id: String,
    /// The configuration.
    pub config: Config,
}

impl Loaded {
    /// The name of the file it came from, for showing.
    pub fn file(&self) -> String {
        match &self.source {
            Source::Default => "Default configuration".to_owned(),
            Source::File(path) | Source::Log(path) => {
                let name = path.rsplit(['/', '\\']).next();
                name.unwrap_or(path).to_owned()
            }
        }
    }

    /// What to call the configuration: its own name, or its file's.
    pub fn title(&self) -> String {
        self.config.name.clone().unwrap_or_else(|| self.file())
    }

    /// Whether there is anything to save: edits, or a configuration that
    /// only a run's log has.
    pub fn unsaved(&self) -> bool {
        self.edited || matches!(self.source, Source::Log(_))
    }
}

/// Saves the loaded configuration in its own file, or if it has none or
/// `elsewhere`, in one the reader chooses. Says where, or why not; `None`
/// if the reader chose no file.
pub async fn save(
    loaded: RwSignal<Option<Loaded>>,
    elsewhere: bool,
) -> Option<Result<String, String>> {
    let args = serde_json::json!({ "elsewhere": elsewhere });
    match tauri::invoke_with::<Option<Loaded>>("save_config", &args).await {
        Ok(saved) => {
            let saved = saved?;
            let text = format!("Saved to {}.", saved.file());
            loaded.set(Some(saved));
            Some(Ok(text))
        }
        Err(e) => Some(Err(e)),
    }
}

/// The desktop app's word that an episode has stopped.
#[derive(Deserialize)]
struct Finished {
    error: Option<String>,
    log: Option<String>,
}

/// A run read from its log.
#[derive(Deserialize)]
struct Run {
    log: String,
    events: Vec<Event>,
}

/// What loading a file brings: a configuration, and from a log, its run.
#[derive(Deserialize)]
struct Opened {
    loaded: Loaded,
    run: Option<Run>,
}

/// The desktop app's state, for a window that has just opened.
#[derive(Deserialize)]
struct Current {
    loaded: Option<Loaded>,
    run: Option<Run>,
    running: bool,
    /// What went wrong before the window opened.
    trouble: Option<String>,
}

/// The run on screen, live or loaded from its log.
#[derive(Clone, Copy)]
struct Shown {
    transcript: RwSignal<Vec<leptos_rich_chat::Message>>,
    /// Where the run's own configuration puts its actors, whatever
    /// configuration is loaded now.
    placements: RwSignal<BTreeMap<String, Placement>>,
    progress: RwSignal<Progress>,
    /// The path of its log.
    log: RwSignal<Option<String>>,
    teller: StoredValue<Teller>,
    /// How many runs have been shown. It is part of each entry's id, as
    /// the transcript keeps what it drew for an id it has seen.
    count: StoredValue<usize>,
}

impl Shown {
    fn new() -> Self {
        Self {
            transcript: RwSignal::new(Vec::new()),
            placements: RwSignal::new(BTreeMap::new()),
            progress: RwSignal::new(Progress::default()),
            log: RwSignal::new(None),
            teller: StoredValue::new(Teller::default()),
            count: StoredValue::new(0),
        }
    }

    /// Shows a new run with its actors at `placed`, and nothing said yet.
    fn start(self, placed: BTreeMap<String, Placement>) {
        self.count.update_value(|n| *n += 1);
        self.teller.set_value(Teller::default());
        self.placements.set(placed);
        self.transcript.set(Vec::new());
    }

    fn push(self, entries: impl IntoIterator<Item = Entry>) {
        let run = self.count.get_value();
        self.transcript.update(|all| {
            for Entry { name, label, text } in entries {
                let id = format!("{run}/{}", all.len());
                // The name decides the look; the label is ours to write, as
                // the chat would write the name alone.
                let body = move || {
                    let (label, text) = (label.clone(), text.clone());
                    view! {
                        {label.map(|label| view! { <div class="rc-sender">{label}</div> })}
                        <div class="rc-bubble">
                            <RichText content=text />
                        </div>
                    }
                };
                all.push(leptos_rich_chat::Message::view(id, name, body));
            }
        });
    }

    /// Shows the live run's next event, which happened at `now`, if that is
    /// known (see [`now`]).
    fn event(self, event: &Event, now: Option<f64>) {
        // Few events change it, and only those need drawing.
        self.progress.maybe_update(|progress| {
            let was = progress.clone();
            progress.event(event, now);
            *progress != was
        });
        if let Some(placed) = started(event) {
            self.start(placed);
        }
        let entries = self.teller.try_update_value(|teller| teller.event(event));
        // Most events show nothing, and need no drawing.
        if let Some(entries) = entries.filter(|entries| !entries.is_empty()) {
            self.push(entries);
        }
    }

    /// Says how the live run ended, and where its log is.
    fn finish(self, log: &str) {
        self.progress.update(Progress::finish);
        self.push(self.teller.with_value(|teller| teller.finish(log)));
    }

    /// Shows `run`, which is over.
    fn load(self, run: &Run) {
        self.start(run.events.iter().find_map(started).unwrap_or_default());
        self.push(entries(&run.events, &run.log));
        let mut progress = Progress::default();
        run.events.iter().for_each(|e| progress.event(e, None));
        progress.finish();
        self.progress.set(progress);
        self.log.set(Some(run.log.clone()));
    }
}

/// The time on a clock that only goes forward, in milliseconds.
fn now() -> f64 {
    window().performance().map_or(0.0, |clock| clock.now())
}

/// How each entry looks, from where its actor is placed:
/// the nth color is the nth of the palette, wrapping around. The app's
/// notices and the game's announcements are centered.
fn names(placed: &BTreeMap<String, Placement>) -> Names {
    let notice = Look::at(Position::Center)
        .background("transparent")
        .foreground("var(--rc-muted)");
    let announce = Look::at(Position::Center)
        .background("color-mix(in srgb, var(--rc-fg, CanvasText) 12%, transparent)")
        .foreground("var(--rc-fg, CanvasText)");
    let names = Names::none().name(NOTICE, notice).name(ANNOUNCE, announce);
    placed.iter().fold(names, |names, (actor, placement)| {
        let (_, background, foreground) = PALETTE[placement.color % PALETTE.len()];
        let side = match placement.side {
            Side::Left => Position::Left,
            Side::Right => Position::Right,
        };
        names.name(
            actor.clone(),
            Look::at(side).background(background).foreground(foreground),
        )
    })
}

#[component]
fn App() -> impl IntoView {
    let loaded = RwSignal::new(None::<Loaded>);
    let error = RwSignal::new(None::<String>);
    let shown = Shown::new();
    let running = RwSignal::new(false);
    // Between pressing Run and the run's first event, while its actors are
    // built. The run before stays on screen until then.
    let starting = RwSignal::new(false);
    let settings = RwSignal::new(Settings::default());
    let show_properties = RwSignal::new(false);
    let defaults = RwSignal::new(Vec::<Default>::new());

    let names = Signal::derive(move || shown.placements.with(names));
    let catalog = Catalog::new();
    provide_context(catalog);

    let tab = window_event_listener(leptos::ev::keydown, |ev| keyboard::on_tab(&ev));
    on_cleanup(move || tab.remove());
    // The settings give the focus back to the button that opens them, once
    // the page under them can have it again.
    Effect::new(move |was_open: Option<bool>| {
        let open = show_properties.get();
        if was_open == Some(true) && !open {
            request_animation_frame(|| keyboard::focus("#settings"));
        }
        open
    });
    // The part of the transcript that scrolls, so the arrow keys can.
    let chat = NodeRef::<leptos::html::Main>::new();
    Effect::new(move || {
        let pane = chat
            .get()
            .and_then(|chat| chat.query_selector(".rc-messages").ok()?);
        if let Some(pane) = pane {
            let _ = pane.set_attribute("tabindex", "0");
            let _ = pane.set_attribute("role", "region");
            let _ = pane.set_attribute("aria-label", "Transcript");
        }
    });

    if tauri::available() {
        spawn_local(catalog.load());
        spawn_local(async move {
            match tauri::invoke("defaults").await {
                Ok(all) => defaults.set(all),
                Err(e) => error.set(Some(e)),
            }
        });
        spawn_local(async move {
            if let Ok(model) = tauri::invoke::<Option<ModelSpec>>("default_model").await {
                settings.update(|s| s.default_model = model);
            }
            tauri::listen("models-refreshed", move |_: serde_json::Value| {
                catalog.refreshed.update(|n| *n += 1)
            })
            .await;
        });
        spawn_local(async move {
            // What was here when the app last closed, or before this page was
            // reloaded, or what a file named on the command line brought.
            match tauri::invoke::<Current>("current").await {
                Ok(current) => {
                    error.set(current.trouble);
                    loaded.set(current.loaded);
                    running.set(current.running);
                    match current.run {
                        Some(run) if current.running => {
                            shown.log.set(Some(run.log));
                            // When they happened is not known here, so there
                            // is no countdown until the game's next status.
                            run.events.iter().for_each(|event| shown.event(event, None));
                        }
                        Some(run) => shown.load(&run),
                        None => {}
                    }
                }
                Err(e) => error.set(Some(e)),
            }
            tauri::listen("episode-log", move |log| shown.log.set(Some(log))).await;
            tauri::listen("episode-event", move |event: Event| {
                starting.set(false);
                shown.event(&event, Some(now()));
            })
            .await;
            tauri::listen("episode-finished", move |finished: Finished| {
                running.set(false);
                starting.set(false);
                // A failure the transcript shows needs no second telling;
                // one outside the run, such as an actor that cannot be
                // built, is not in it.
                let told = finished.log.is_some() && shown.teller.with_value(Teller::failed);
                error.set(
                    finished
                        .error
                        .filter(|_| !told)
                        .map(|e| format!("The episode failed: {e}")),
                );
                if let Some(log) = finished.log {
                    shown.finish(&log);
                }
            })
            .await;
        });
    } else {
        error.set(Some(
            "Free Agent runs its actors in the desktop app: start it with `cargo tauri dev` in gui/."
                .into(),
        ));
    }

    // The window has the configuration's name, as a document's window has the
    // document's.
    let title = Memo::new(move |_| {
        loaded.with(|l| match l {
            Some(l) if l.edited => format!("{} — Edited", l.title()),
            Some(l) => l.title(),
            None => "Free Agent".to_owned(),
        })
    });
    Effect::new(move || {
        let args = serde_json::json!({ "title": title.get() });
        if tauri::available() {
            spawn_local(async move {
                if let Err(e) = tauri::invoke_with::<()>("set_title", &args).await {
                    leptos::logging::error!("could not set the window's title: {e}");
                }
            });
        }
    });

    // Loading would swap the configuration under the settings' edits.
    let can_load = move || !running.get() && !show_properties.get();
    let show = move |opened: Result<Option<Opened>, String>| match opened {
        Ok(Some(opened)) => {
            error.set(None);
            loaded.set(Some(opened.loaded));
            if let Some(run) = opened.run {
                shown.load(&run);
            }
        }
        Ok(None) => {}
        Err(e) => error.set(Some(e)),
    };
    let load = move || {
        if can_load() {
            spawn_local(async move { show(tauri::invoke("open").await) });
        }
    };
    let load_default = move |id: String| {
        if can_load() {
            let args = serde_json::json!({ "id": id });
            spawn_local(async move { show(tauri::invoke_with("open_default", &args).await) });
        }
    };
    // With the settings open, their buttons know whether there is anything
    // to save, and they say how it went.
    let save_from_menu = move |elsewhere: bool| {
        if show_properties.get() {
            keyboard::press(if elsewhere { "#save-as" } else { "#save" });
        } else if elsewhere || loaded.with(|l| l.as_ref().is_some_and(Loaded::unsaved)) {
            spawn_local(async move {
                if let Some(result) = save(loaded, elsewhere).await {
                    error.set(result.err());
                }
            });
        }
    };

    let run = move || {
        error.set(None);
        running.set(true);
        starting.set(true);
        spawn_local(async move {
            if let Err(e) = tauri::invoke::<()>("run").await {
                running.set(false);
                starting.set(false);
                error.set(Some(e));
            }
        });
    };

    let stop_episode = move || {
        spawn_local(async move {
            let _ = tauri::invoke::<()>("stop").await;
        });
    };

    let can_run = move || loaded.with(Option::is_some) || running.get();
    let run_or_stop = move || {
        if running.get() {
            stop_episode();
        } else if can_run() {
            run();
        }
    };

    // Each menu item does what its button does.
    if tauri::available() {
        spawn_local(async move {
            // Untracked: these run outside any reactive owner.
            tauri::listen("menu-load", move |()| untrack(load)).await;
            tauri::listen("menu-new", move |id: String| untrack(|| load_default(id))).await;
            tauri::listen("menu-save", move |()| untrack(|| save_from_menu(false))).await;
            tauri::listen("menu-save-as", move |()| untrack(|| save_from_menu(true))).await;
            tauri::listen("menu-run", move |()| untrack(run_or_stop)).await;
            tauri::listen("menu-settings", move |()| show_properties.set(true)).await;
        });
    }

    view! {
        <RichChatStyle names=names />
        <div class="app" inert=move || show_properties.get()>
            <header class="toolbar">
                <Status progress=shown.progress starting=starting />
                <span class="spacer"></span>
                <IconButton
                    id="load"
                    icon=icons::LOAD
                    label="Load"
                    tooltip=Signal::derive(move || {
                        if can_load() { "Load a configuration or a run log" } else { "Stop the run to load" }
                    })
                    disabled=Signal::derive(move || !can_load())
                    on_click=load
                />
                <IconButton
                    id="run"
                    icon=Signal::derive(move || if running.get() { icons::STOP } else { icons::RUN })
                    label=Signal::derive(move || if running.get() { "Stop" } else { "Run" })
                    tooltip=Signal::derive(move || {
                        if running.get() {
                            "Stop the run"
                        } else if can_run() {
                            "Run the configuration"
                        } else {
                            "Load a configuration first"
                        }
                    })
                    disabled=Signal::derive(move || !can_run())
                    on_click=run_or_stop
                />
                <IconButton
                    id="settings"
                    icon=icons::SETTINGS
                    label="Settings"
                    tooltip="Settings"
                    on_click=move || show_properties.set(true)
                />
            </header>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <main class="chat" node_ref=chat>
                // No warm-up: it compiles 16 languages' highlighting on the
                // page's one thread, which freezes the window after launch.
                <Transcript
                    messages=shown.transcript
                    warm_up=false
                    empty="Load a configuration and run it to see the actors talk, or load the log of a past run."
                />
            </main>
            <LogBar log=shown.log />
        </div>
        <Show when=move || show_properties.get()>
            <Properties settings=settings loaded=loaded defaults=defaults open=show_properties />
        </Show>
    }
}

/// How the run on screen stands: where its game is, and the time left.
#[component]
fn Status(progress: RwSignal<Progress>, starting: RwSignal<bool>) -> impl IntoView {
    let clock = RwSignal::new(now());
    if let Ok(ticks) = set_interval_with_handle(
        move || clock.set(now()),
        // Often enough that no second is skipped.
        Duration::from_millis(250),
    ) {
        on_cleanup(move || ticks.clear());
    }
    let text = Memo::new(move |_| match starting.get() {
        true => "Starting…".to_owned(),
        false => progress.with(Progress::text),
    });
    let left = Memo::new(move |_| {
        if starting.get() {
            return None;
        }
        // The clock may be a tick behind what has just begun.
        clock.track();
        progress.with(|progress| progress.left(now()))
    });
    view! {
        <span class="status">
            <span role="status">{text}</span>
            {move || left.get().map(|left| view! { " · " <span role="timer">{left}</span> })}
        </span>
    }
}

/// The bar at the bottom: the path of the log of the run on screen, to
/// select or to copy with its button.
#[component]
fn LogBar(log: RwSignal<Option<String>>) -> impl IntoView {
    let path = NodeRef::<leptos::html::Code>::new();
    let copied = RwSignal::new(false);
    Effect::new(move || {
        log.track();
        copied.set(false);
    });
    let copy = move || {
        if let Some(path) = path.get_untracked()
            && keyboard::copy(&path)
        {
            copied.set(true);
            set_timeout(move || copied.set(false), Duration::from_secs(2));
        }
    };
    view! {
        <footer class="log">
            {move || match log.get() {
                Some(log) => view! { "Log: " <code node_ref=path>{log}</code> }.into_any(),
                None => "No log yet".into_any(),
            }}
            <Show when=move || log.with(Option::is_some)>
                <IconButton
                    id="copy-log"
                    icon=Signal::derive(move || if copied.get() { icons::COPIED } else { icons::COPY })
                    label=Signal::derive(move || if copied.get() { "Copied" } else { "Copy the log's path" })
                    tooltip=Signal::derive(move || if copied.get() { "Copied" } else { "Copy the log's path" })
                    on_click=copy
                />
            </Show>
        </footer>
    }
}
