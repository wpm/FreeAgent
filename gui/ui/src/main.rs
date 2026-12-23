//! The front end of the Free Agent desktop app: a chatroom that shows every
//! message the actors send.
//!
//! Load a configuration (the same YAML file the command line program reads),
//! then run an episode. The actors run natively, in the desktop app; this
//! page asks it for things by command and hears what happens by event (see
//! [`tauri`]).

mod icons;
mod layout;
mod picker;
mod properties;
mod tauri;

use free_agent_types::{Config, Event};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_rich_chat::{Look, Names, Position, RichChatStyle, Transcript};
use serde::Deserialize;

use icons::IconButton;
use layout::{PALETTE, Side, announcement, placements};
use picker::{Catalog, ModelSpec};
use properties::{Properties, Settings};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

/// The configuration the app runs, and the file it came from.
#[derive(Clone, Deserialize)]
pub struct Loaded {
    /// The configuration file's path, as the desktop app gives it.
    pub file: String,
    /// The configuration.
    pub config: Config,
}

/// The desktop app's word that an episode has stopped.
#[derive(Deserialize)]
struct Finished {
    error: Option<String>,
    log: Option<String>,
}

/// The name of the transcript entries that are the app's, not an actor's.
const NOTICE: &str = "notice";

/// The name of the transcript entries that announce a change in the game.
const ANNOUNCE: &str = "announce";

/// Where each actor's bubbles sit and their colors, by [`placements`]:
/// the nth color is the nth of the palette, wrapping around. The app's
/// notices and the game's announcements are centered.
fn names(config: Option<&Config>) -> Names {
    let notice = Look::at(Position::Center)
        .background("transparent")
        .foreground("var(--rc-muted)");
    let announce = Look::at(Position::Center)
        .background("color-mix(in srgb, var(--rc-fg, CanvasText) 12%, transparent)")
        .foreground("var(--rc-fg, CanvasText)");
    let names = Names::none().name(NOTICE, notice).name(ANNOUNCE, announce);
    config
        .map(placements)
        .into_iter()
        .flatten()
        .fold(names, |names, (actor, placement)| {
            let (_, background, foreground) = PALETTE[placement.color % PALETTE.len()];
            let side = match placement.side {
                Side::Left => Position::Left,
                Side::Right => Position::Right,
                Side::Center => Position::Center,
            };
            names.name(
                actor,
                Look::at(side).background(background).foreground(foreground),
            )
        })
}

#[component]
fn App() -> impl IntoView {
    let loaded = RwSignal::new(None::<Loaded>);
    let load_error = RwSignal::new(None::<String>);
    let transcript = RwSignal::new(Vec::<leptos_rich_chat::Message>::new());
    let running = RwSignal::new(false);
    let settings = RwSignal::new(Settings::default());
    let show_properties = RwSignal::new(false);

    // Each actor's side and color follow from the loaded configuration.
    let names =
        Signal::derive(move || loaded.with(|loaded| names(loaded.as_ref().map(|l| &l.config))));
    let catalog = Catalog::new();
    provide_context(catalog);

    // Escape closes the settings, wherever the focus is.
    let escape = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            show_properties.set(false);
        }
    });
    on_cleanup(move || escape.remove());

    // Entry ids only need to be unique within the transcript.
    let notice = move |text: String| {
        transcript.update(|all| {
            let id = format!("notice/{}", all.len());
            all.push(leptos_rich_chat::Message::new(id, NOTICE, text));
        });
    };

    if tauri::available() {
        spawn_local(catalog.load());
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
            // A configuration named on the command line is loaded already.
            if let Ok(Some(current)) = tauri::invoke::<Option<Loaded>>("current_config").await {
                loaded.set(Some(current));
            }
            tauri::listen("episode-event", move |event: Event| match event {
                Event::Log { .. } => {
                    if let Some(text) = announcement(&event) {
                        transcript.update(|all| {
                            let id = format!("announce/{}", all.len());
                            all.push(leptos_rich_chat::Message::new(id, ANNOUNCE, text));
                        });
                    }
                }
                Event::Send { message, .. } => {
                    if let Some(text) = layout::balloon_text(&message) {
                        transcript.update(|all| {
                            all.push(leptos_rich_chat::Message::new(
                                message.id.clone(),
                                message.from.clone(),
                                text,
                            ))
                        });
                    }
                }
                Event::Stop { by } => notice(match by {
                    Some(actor) => format!("*{actor} stopped the episode.*"),
                    None => "*The episode was stopped.*".to_string(),
                }),
                Event::Error { actor, id, error } => {
                    notice(format!("**{actor} failed handling {id}:** {error}"))
                }
                Event::Start { .. } | Event::Deliver { .. } | Event::Timer { .. } => {}
            })
            .await;
            tauri::listen("episode-finished", move |finished: Finished| {
                running.set(false);
                if let Some(error) = finished.error {
                    notice(format!("**The episode failed:** {error}"));
                }
                if let Some(log) = finished.log {
                    notice(format!("*Log: `{log}`*"));
                }
            })
            .await;
        });
    } else {
        load_error.set(Some(
            "Free Agent runs its actors in the desktop app: start it with `cargo tauri dev` in gui/."
                .into(),
        ));
    }

    let can_load = move || !running.get();
    let load = move || {
        if !can_load() {
            return;
        }
        spawn_local(async move {
            match tauri::invoke::<Option<Loaded>>("open_config").await {
                Ok(Some(opened)) => {
                    load_error.set(None);
                    loaded.set(Some(opened));
                }
                Ok(None) => {}
                Err(e) => load_error.set(Some(e)),
            }
        });
    };

    let run = move || {
        transcript.set(Vec::new());
        running.set(true);
        spawn_local(async move {
            if let Err(e) = tauri::invoke::<()>("run").await {
                running.set(false);
                notice(format!("**Could not run:** {e}"));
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
            tauri::listen("menu-run", move |()| untrack(run_or_stop)).await;
            tauri::listen("menu-settings", move |()| show_properties.set(true)).await;
        });
    }

    view! {
        <RichChatStyle names=names />
        <div class="app">
            <header class="toolbar">
                <span class="config-name">
                    {move || match loaded.get() {
                        Some(l) => l.file,
                        None => "No configuration loaded".to_string(),
                    }}
                </span>
                <span class="spacer"></span>
                <IconButton
                    icon=icons::LOAD
                    label="Load"
                    tooltip=Signal::derive(move || {
                        if can_load() { "Load a configuration" } else { "Stop the run to load" }
                    })
                    disabled=Signal::derive(move || !can_load())
                    on_click=load
                />
                <IconButton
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
                    icon=icons::SETTINGS
                    label="Settings"
                    tooltip="Settings"
                    on_click=move || show_properties.set(true)
                />
            </header>
            {move || load_error.get().map(|e| view! { <p class="error">{e}</p> })}
            <main class="chat">
                <Transcript
                    messages=transcript
                    show_names=true
                    empty="Load a configuration and run an episode to see the actors talk."
                />
            </main>
        </div>
        <Show when=move || show_properties.get()>
            <Properties settings=settings loaded=loaded open=show_properties />
        </Show>
    }
}
