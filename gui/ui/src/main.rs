//! The front end of the Free Agent desktop app: a chatroom that shows every
//! message the actors send.
//!
//! Load a configuration (the same YAML file the command line program reads),
//! then run an episode. The actors run natively, in the desktop app; this
//! page asks it for things by command and hears what happens by event (see
//! [`tauri`]).

mod properties;
mod tauri;

use free_agent_types::{Config, Event};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_rich_chat::{Look, Names, Position, RichChatStyle, Transcript};
use serde::Deserialize;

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
    log: String,
}

/// The name of the transcript entries that are the app's, not an actor's.
const NOTICE: &str = "notice";

/// The actors' colors, as (bubble, text), in the order they are handed
/// out: the primary colors first, then the secondary ones, then a few
/// more. Fixed, so the same configuration looks the same every run. Each
/// is dark or bright enough to read on both the light and dark themes.
const PALETTE: [(&str, &str); 10] = [
    ("#d32f2f", "#ffffff"), // red
    ("#1565c0", "#ffffff"), // blue
    ("#fbc02d", "#1f2328"), // yellow
    ("#2e7d32", "#ffffff"), // green
    ("#ef6c00", "#ffffff"), // orange
    ("#6a1b9a", "#ffffff"), // purple
    ("#00838f", "#ffffff"), // teal
    ("#c2185b", "#ffffff"), // pink
    ("#6d4c41", "#ffffff"), // brown
    ("#546e7a", "#ffffff"), // slate
];

/// Where each actor's bubbles sit and their colors. The actors come in
/// the configuration's order (alphabetical by name): the nth gets the nth
/// color, wrapping around, and the sides alternate, left first, so they
/// split evenly between left and right.
fn names<'a>(actors: impl Iterator<Item = &'a String>) -> Names {
    let notice = Look::at(Position::Center)
        .background("transparent")
        .foreground("var(--rc-muted)");
    actors
        .enumerate()
        .fold(Names::none().name(NOTICE, notice), |names, (i, actor)| {
            let (background, foreground) = PALETTE[i % PALETTE.len()];
            let side = if i % 2 == 0 {
                Position::Left
            } else {
                Position::Right
            };
            names.name(
                actor.as_str(),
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
    let names = Signal::derive(move || {
        loaded.with(|loaded| names(loaded.iter().flat_map(|l| l.config.actors.keys())))
    });

    // The desktop app's Settings… menu item (Cmd+, or Ctrl+,) opens the
    // properties; Escape closes them, wherever the focus is.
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
        spawn_local(async move {
            // A configuration named on the command line is loaded already.
            if let Ok(Some(current)) = tauri::invoke::<Option<Loaded>>("current_config").await {
                loaded.set(Some(current));
            }
            tauri::listen("episode-event", move |event: Event| match event {
                Event::Send { message, .. } => transcript.update(|all| {
                    all.push(leptos_rich_chat::Message::new(
                        message.id.clone(),
                        message.from.clone(),
                        message.to_string(),
                    ))
                }),
                Event::Stop { by } => notice(match by {
                    Some(actor) => format!("*{actor} stopped the episode.*"),
                    None => "*The episode was stopped.*".to_string(),
                }),
                Event::Error { actor, id, error } => {
                    notice(format!("**{actor} failed handling {id}:** {error}"))
                }
                Event::Start | Event::Deliver { .. } | Event::Log { .. } | Event::Timer { .. } => {}
            })
            .await;
            tauri::listen("open-properties", move |()| show_properties.set(true)).await;
            tauri::listen("episode-finished", move |finished: Finished| {
                running.set(false);
                if let Some(error) = finished.error {
                    notice(format!("**The episode failed:** {error}"));
                }
                notice(format!("*Log: `{}`*", finished.log));
            })
            .await;
        });
    } else {
        load_error.set(Some(
            "Free Agent runs its actors in the desktop app: start it with `cargo tauri dev` in gui/."
                .into(),
        ));
    }

    let open = move |_| {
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

    let run = move |_| {
        transcript.set(Vec::new());
        running.set(true);
        spawn_local(async move {
            if let Err(e) = tauri::invoke::<()>("run").await {
                running.set(false);
                notice(format!("**Could not run:** {e}"));
            }
        });
    };

    let stop_episode = move |_| {
        spawn_local(async move {
            let _ = tauri::invoke::<()>("stop").await;
        });
    };

    let can_run = move || loaded.with(Option::is_some) && !running.get();

    view! {
        <RichChatStyle names=names />
        <div class="app">
            <header class="toolbar">
                <button on:click=open>"Load configuration…"</button>
                <span class="config-name">
                    {move || match loaded.get() {
                        Some(l) => l.file,
                        None => "No configuration loaded".to_string(),
                    }}
                </span>
                <span class="spacer"></span>
                <Show
                    when=move || running.get()
                    fallback=move || {
                        view! {
                            <button
                                on:click=run
                                disabled=move || !can_run()
                                title=move || {
                                    if loaded.with(Option::is_none) {
                                        "Load a configuration first"
                                    } else {
                                        "Run an episode"
                                    }
                                }
                            >
                                "Run"
                            </button>
                        }
                    }
                >
                    <button on:click=stop_episode>"Stop"</button>
                </Show>
                <button
                    class="icon"
                    title="Properties"
                    aria-label="Properties"
                    on:click=move |_| show_properties.set(true)
                >
                    "⚙"
                </button>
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
