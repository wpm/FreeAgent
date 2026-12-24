//! The Settings window, a modal: general settings, plus a tab for the loaded
//! configuration when there is one.

use free_agent_types::{ActorSettings, Config};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::Loaded;
use crate::picker::{ModelPicker, ModelSpec};
use crate::tauri;

/// Settings that belong to the app rather than to a configuration.
#[derive(Clone, Default)]
pub struct Settings {
    /// The model an actor uses when neither its settings nor the
    /// configuration's defaults name one. The desktop app keeps it.
    pub default_model: Option<ModelSpec>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    General,
    Configuration,
}

#[component]
pub fn Properties(
    settings: RwSignal<Settings>,
    loaded: RwSignal<Option<Loaded>>,
    /// Cleared to close the modal.
    open: RwSignal<bool>,
) -> impl IntoView {
    let tab = RwSignal::new(Tab::General);
    // The configuration tab exists only while a configuration is loaded.
    Effect::new(move || {
        if loaded.with(Option::is_none) && tab.get() == Tab::Configuration {
            tab.set(Tab::General);
        }
    });
    let close = move || open.set(false);
    let tab_button = move |which: Tab, label: &'static str| {
        view! {
            <button
                role="tab"
                class:selected=move || tab.get() == which
                aria-selected=move || (tab.get() == which).to_string()
                on:click=move |_| tab.set(which)
            >
                {label}
            </button>
        }
    };

    view! {
        <div class="backdrop" on:click=move |_| close()>
            <div
                class="modal"
                role="dialog"
                aria-modal="true"
                aria-label="Settings"
                on:click=|ev| ev.stop_propagation()
            >
                <header>
                    <h2>"Settings"</h2>
                    <button class="icon" aria-label="Close" on:click=move |_| close()>
                        "✕"
                    </button>
                </header>
                <nav role="tablist">
                    {tab_button(Tab::General, "General")}
                    {move || {
                        loaded.with(Option::is_some).then(|| tab_button(Tab::Configuration, "Configuration"))
                    }}
                </nav>
                <section role="tabpanel">
                    {move || match tab.get() {
                        Tab::General => view! { <General settings=settings /> }.into_any(),
                        Tab::Configuration => view! { <Configuration loaded=loaded /> }.into_any(),
                    }}
                </section>
            </div>
        </div>
    }
}

#[component]
fn General(settings: RwSignal<Settings>) -> impl IntoView {
    let error = RwSignal::new(None::<String>);
    let choose = move |model: Option<ModelSpec>| {
        let Some(model) = model else { return };
        settings.update(|s| s.default_model = Some(model.clone()));
        spawn_local(async move {
            let result =
                tauri::invoke_with::<()>("set_default_model", &json!({ "model": model })).await;
            error.set(result.err());
        });
    };
    view! {
        <div class="field">
            <span>"Default model"</span>
            <ModelPicker
                value=Signal::derive(move || settings.with(|s| s.default_model.clone()))
                on_change=choose
                unset="None chosen"
                required=true
            />
            <small>
                "For actors whose configuration names no model, in their settings or in defaults:."
            </small>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
        </div>
    }
}

/// Whose settings a row of the configuration tab edits.
#[derive(Clone, PartialEq)]
enum Target {
    /// The configuration's `defaults:`.
    Defaults,
    /// The actor of this name.
    Actor(String),
}

/// The settings `target` names in `config`, if it has them.
fn settings<'a>(config: &'a Config, target: &Target) -> Option<&'a ActorSettings> {
    match target {
        Target::Defaults => Some(&config.defaults),
        Target::Actor(name) => config.actors.get(name).map(|actor| &actor.settings),
    }
}

/// The settings `target` names in `config`, to change.
fn settings_mut<'a>(config: &'a mut Config, target: &Target) -> Option<&'a mut ActorSettings> {
    match target {
        Target::Defaults => Some(&mut config.defaults),
        Target::Actor(name) => config.actors.get_mut(name).map(|actor| &mut actor.settings),
    }
}

/// Sets `key` in `target`'s settings to `value`, or removes it for `None`.
fn set(config: &mut Config, target: &Target, key: &str, value: Option<Value>) {
    if let Some(settings) = settings_mut(config, target) {
        match value {
            Some(value) => settings.insert(key.to_string(), value),
            None => settings.remove(key),
        };
    }
}

/// The model and temperature of the defaults and of each actor, for the
/// next run, and a button that writes them to the configuration's file.
#[component]
fn Configuration(loaded: RwSignal<Option<Loaded>>) -> impl IntoView {
    let message = RwSignal::new(None::<Result<String, String>>);
    // Rows are drawn again only when another configuration is loaded, so
    // an edit does not take the focus from the field being edited.
    let rows = Memo::new(move |_| {
        loaded.with(|loaded| {
            loaded.as_ref().map(|l| {
                let actors = l.config.actors.iter().map(|(name, actor)| {
                    (
                        Target::Actor(name.clone()),
                        name.clone(),
                        actor.kind.clone(),
                    )
                });
                std::iter::once((Target::Defaults, "defaults:".to_string(), String::new()))
                    .chain(actors)
                    .collect::<Vec<_>>()
            })
        })
    });
    let edit = move |target: Target, key: &'static str, value: Option<Value>| {
        loaded.update(|loaded| {
            if let Some(loaded) = loaded {
                set(&mut loaded.config, &target, key, value);
            }
        });
        message.set(None);
        let Some(config) = loaded.with_untracked(|l| l.as_ref().map(|l| l.config.clone())) else {
            return;
        };
        spawn_local(async move {
            if let Err(e) =
                tauri::invoke_with::<()>("set_config", &json!({ "config": config })).await
            {
                message.set(Some(Err(e)));
            }
        });
    };
    let save = move |_| {
        let Some(config) = loaded.with_untracked(|l| l.as_ref().map(|l| l.config.clone())) else {
            return;
        };
        spawn_local(async move {
            let args = json!({ "config": config });
            match tauri::invoke_with::<Option<Loaded>>("save_config", &args).await {
                Ok(Some(saved)) => {
                    loaded.set(Some(saved));
                    message.set(Some(Ok("Saved.".to_string())));
                }
                // The reader chose no file.
                Ok(None) => {}
                Err(e) => message.set(Some(Err(e))),
            }
        });
    };
    let row = move |(target, label, kind): (Target, String, String)| {
        let get = {
            let target = target.clone();
            move |key: &str| {
                loaded.with(|l| {
                    l.as_ref()
                        .and_then(|l| settings(&l.config, &target)?.get(key).cloned())
                })
            }
        };
        let model = {
            let get = get.clone();
            Signal::derive(move || get("model").and_then(|v| serde_json::from_value(v).ok()))
        };
        let temperature = move || {
            get("temperature")
                .map(|v| v.to_string())
                .unwrap_or_default()
        };
        let unset = if target == Target::Defaults {
            "Default model"
        } else {
            "From defaults"
        };
        let on_model = {
            let target = target.clone();
            move |spec: Option<ModelSpec>| {
                edit(
                    target.clone(),
                    "model",
                    spec.map(|spec| serde_json::to_value(spec).unwrap_or_default()),
                );
            }
        };
        let on_temperature = move |ev| {
            let text = event_target_value(&ev);
            let text = text.trim();
            if text.is_empty() {
                edit(target.clone(), "temperature", None);
            } else if let Ok(t) = text.parse::<f64>() {
                edit(target.clone(), "temperature", Some(json!(t)));
            }
        };
        view! {
            <tr>
                <td>{label}</td>
                <td>{kind}</td>
                <td><ModelPicker value=model on_change=on_model unset=unset /></td>
                <td>
                    <input
                        type="number"
                        step="0.1"
                        min="0"
                        class="temperature"
                        placeholder="—"
                        prop:value=temperature
                        on:change=on_temperature
                    />
                </td>
            </tr>
        }
    };
    view! {
        <p>"From " <code>{move || loaded.with(|l| l.as_ref().map(|l| l.file.clone()))}</code></p>
        <table>
            <thead>
                <tr><th></th><th>"Kind"</th><th>"Model"</th><th>"Temperature"</th></tr>
            </thead>
            <tbody>
                {move || rows.get().map(|rows| rows.into_iter().map(row).collect_view())}
            </tbody>
        </table>
        <p class="actions">
            <small>"Edits apply to the next run."</small>
            <span class="spacer"></span>
            {move || {
                message
                    .get()
                    .map(|m| match m {
                        Ok(text) => view! { <small>{text}</small> }.into_any(),
                        Err(e) => view! { <small class="error">{e}</small> }.into_any(),
                    })
            }}
            <button on:click=save title="Write the configuration to its file (its comments are lost)">
                "Save"
            </button>
        </p>
    }
}
