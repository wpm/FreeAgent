//! Free Agent in the browser: a chatroom that shows every message the agents
//! send, while they run in the page.
//!
//! Load a configuration (the same YAML file the command line program reads),
//! then run an episode. The agents run in this page, on its one thread, just
//! as they do in the command line program.

mod properties;

use free_agent::Event;
use free_agent::config::Config;
use futures::channel::oneshot;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_rich_chat::{Look, Names, Position, RichChatStyle, Transcript};
use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlInputElement;

use properties::{Properties, Settings};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

/// The configuration this instance runs, and the file it came from.
#[derive(Clone)]
pub struct Loaded {
    pub file: String,
    pub config: Config,
}

/// The name of the transcript entries that are the app's, not an agent's.
const NOTICE: &str = "notice";

#[component]
fn App() -> impl IntoView {
    let loaded = RwSignal::new(None::<Loaded>);
    let load_error = RwSignal::new(None::<String>);
    let transcript = RwSignal::new(Vec::<leptos_rich_chat::Message>::new());
    // Present while an episode runs: sending on it, or dropping it, stops
    // the episode.
    let stop = StoredValue::new(None::<oneshot::Sender<()>>);
    let running = RwSignal::new(false);
    let settings = RwSignal::new(Settings::default());
    let show_properties = RwSignal::new(false);

    let names = Names::none().name(
        NOTICE,
        Look::at(Position::Center)
            .background("transparent")
            .foreground("var(--rc-muted)"),
    );

    let on_file = move |ev: leptos::ev::Event| {
        let input: HtmlInputElement = event_target(&ev);
        let Some(file) = input.files().and_then(|files| files.get(0)) else {
            return;
        };
        // Choosing the same file again should load it again.
        input.set_value("");
        spawn_local(async move {
            let name = file.name();
            let text = match JsFuture::from(file.text()).await {
                Ok(text) => text.as_string().unwrap_or_default(),
                Err(e) => {
                    load_error.set(Some(format!("Could not read {name}: {e:?}")));
                    return;
                }
            };
            match Config::from_yaml(&text) {
                Ok(config) => {
                    load_error.set(None);
                    loaded.set(Some(Loaded { file: name, config }));
                }
                Err(e) => load_error.set(Some(format!("{name} is not a configuration: {e:#}"))),
            }
        });
    };

    let run = move |_| {
        let Some(Loaded { config, .. }) = loaded.get_untracked() else {
            return;
        };
        transcript.set(Vec::new());
        let notice = move |id: &str, text: String| {
            transcript.update(|all| all.push(leptos_rich_chat::Message::new(id, NOTICE, text)));
        };
        // The log goes nowhere for now; the transcript shows the messages.
        let mut env = match config.environment(std::io::sink()) {
            Ok(env) => env,
            Err(e) => return notice("error", format!("Could not start: {e:#}")),
        };
        env.observe(move |event| match event {
            Event::Send { message } => transcript.update(|all| {
                all.push(leptos_rich_chat::Message::new(
                    message.id.clone(),
                    message.from.clone(),
                    message.to_string(),
                ))
            }),
            Event::Stop { by } => notice(
                "stop",
                match by {
                    Some(agent) => format!("*{agent} stopped the episode.*"),
                    None => "*The episode was stopped.*".to_string(),
                },
            ),
            Event::Error { agent, id, error } => notice(
                "error",
                format!("**{agent} failed handling {id}:** {error}"),
            ),
            Event::Start | Event::Deliver { .. } | Event::Log { .. } => {}
        });
        let (stop_tx, stop_rx) = oneshot::channel();
        stop.set_value(Some(stop_tx));
        running.set(true);
        spawn_local(async move {
            // Either a Stop press or the sender being dropped stops it.
            let _ = env
                .start(async {
                    let _ = stop_rx.await;
                })
                .await;
            stop.set_value(None);
            running.set(false);
        });
    };

    let stop_episode = move |_| {
        if let Some(tx) = stop.try_update_value(Option::take).flatten() {
            let _ = tx.send(());
        }
    };

    let can_run = move || loaded.with(Option::is_some) && !running.get();

    view! {
        <RichChatStyle names=names />
        <div class="app">
            <header class="toolbar">
                <label class="button">
                    "Load configuration…"
                    <input type="file" accept=".yaml,.yml" on:change=on_file hidden />
                </label>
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
                    empty="Load a configuration and run an episode to see the agents talk."
                />
            </main>
        </div>
        <Show when=move || show_properties.get()>
            <Properties settings=settings loaded=loaded open=show_properties />
        </Show>
    }
}
