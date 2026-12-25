//! The Settings window, a modal: general settings, plus a tab for the loaded
//! configuration when there is one.

use free_agent_types::Config;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

use crate::Loaded;
use crate::picker::{ModelPicker, ModelSpec};
use crate::target::{Row, Target, rows, tidy, users};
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

/// The model and temperature of the defaults, of the players and their
/// roles, and of each actor, and every prompt, for the next run, and a
/// button that writes them to the configuration's file.
#[component]
fn Configuration(loaded: RwSignal<Option<Loaded>>) -> impl IntoView {
    let message = RwSignal::new(None::<Result<String, String>>);
    // Rows are drawn again only when another configuration is loaded, so
    // an edit does not take the focus from the field being edited.
    let rows = Memo::new(move |_| {
        loaded.with(|loaded| {
            loaded
                .as_ref()
                .map(|l| (l.config.players.is_some(), rows(&l.config)))
        })
    });
    let edit = move |change: &dyn Fn(&mut Config)| {
        loaded.update(|loaded| {
            if let Some(loaded) = loaded {
                change(&mut loaded.config);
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
    let prompts = Memo::new(move |_| {
        loaded.with(|l| {
            let config = &l.as_ref()?.config;
            let names = config.prompts.keys();
            Some(
                names
                    .map(|name| (name.clone(), users(config, name)))
                    .collect::<Vec<_>>(),
            )
        })
    });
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
    let row = move |Row {
                        target,
                        label,
                        kind,
                    }: Row,
                    counted: bool| {
        let get = {
            let target = target.clone();
            move |key: &str| loaded.with(|l| target.get(&l.as_ref()?.config, key).cloned())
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
        let unset = target.otherwise();
        let built_from = {
            let target = target.clone();
            move || {
                let prompts = loaded.with(|l| Some(target.prompts(&l.as_ref()?.config)));
                prompts
                    .filter(|names: &Vec<String>| !names.is_empty())
                    .map(|names| view! { <small>"Prompts: " {names.join(", ")}</small> })
            }
        };
        let count = counted.then(|| {
            let cell = target
                .counts()
                .then(|| count_field(target.clone(), loaded, edit));
            view! { <td>{cell}</td> }
        });
        let on_model = {
            let target = target.clone();
            move |spec: Option<ModelSpec>| {
                let model = spec.map(|spec| serde_json::to_value(spec).unwrap_or_default());
                edit(&|config| target.set(config, "model", model.clone()));
            }
        };
        let on_temperature = move |ev| {
            let text = event_target_value(&ev);
            let text = text.trim();
            if text.is_empty() {
                edit(&|config| target.set(config, "temperature", None));
            } else if let Ok(t) = text.parse::<f64>() {
                edit(&|config| target.set(config, "temperature", Some(json!(t))));
            }
        };
        view! {
            <tr>
                <td>{label} {built_from}</td>
                <td>{kind}</td>
                {count}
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
                <tr>
                    <th></th>
                    <th>"Kind"</th>
                    {move || {
                        rows.get()
                            .is_some_and(|(counted, _)| counted)
                            .then(|| view! { <th>"Players"</th> })
                    }}
                    <th>"Model"</th>
                    <th>"Temperature"</th>
                </tr>
            </thead>
            <tbody>
                {move ||
                    rows.get()
                        .map(|(counted, rows)| {
                            rows.into_iter().map(|r| row(r, counted)).collect_view()
                        })
                }
            </tbody>
        </table>
        {move || {
            prompts
                .get()
                .unwrap_or_default()
                .into_iter()
                .map(|(name, users)| prompt_field(name, users, loaded, edit))
                .collect_view()
        }}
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

/// The prompt called `name`, in full, to edit, with the actors and roles
/// built from it.
fn prompt_field(
    name: String,
    users: Vec<String>,
    loaded: RwSignal<Option<Loaded>>,
    edit: impl Fn(&dyn Fn(&mut Config)) + 'static,
) -> impl IntoView {
    let kept = {
        let name = name.clone();
        move || {
            loaded
                .with(|l| l.as_ref()?.config.prompts.get(&name).cloned())
                .unwrap_or_default()
        }
    };
    // What is in the box differs from what is kept while a line being typed
    // ends in a space, and must not be tidied under the reader's fingers.
    let typed = StoredValue::new(untrack(&kept));
    let shown = move || {
        let kept = kept();
        if typed.with_value(|typed| tidy(typed) != kept) {
            typed.set_value(kept);
        }
        typed.get_value()
    };
    // At each key rather than when the box is left, as Escape closes the
    // window without leaving it.
    let on_input = {
        let name = name.clone();
        move |ev| {
            let text = event_target_value(&ev);
            typed.set_value(text.clone());
            edit(&|config| {
                config.prompts.insert(name.clone(), tidy(&text));
            });
        }
    };
    let users = if users.is_empty() {
        "Used by nobody".to_owned()
    } else {
        format!("Used by {}", users.join(", "))
    };
    // Tall enough for the whole prompt, long lines folded.
    let rows = typed.with_value(|text| {
        let folded = text.lines().map(|line| 1 + line.chars().count() / 90);
        folded.sum::<usize>().max(2)
    });
    view! {
        <label class="field prompt">
            <span><code>{name}</code> " " <small>{users}</small></span>
            <textarea rows=rows.to_string() prop:value=shown on:input=on_input></textarea>
        </label>
    }
}

/// How many players `target` is for. A block's may be left empty, for the
/// players the other blocks leave over.
fn count_field(
    target: Target,
    loaded: RwSignal<Option<Loaded>>,
    edit: impl Fn(&dyn Fn(&mut Config)) + 'static,
) -> impl IntoView {
    let count = {
        let target = target.clone();
        move || {
            loaded
                .with(|l| target.count(&l.as_ref()?.config))
                .map(|n| n.to_string())
                .unwrap_or_default()
        }
    };
    let on_count = move |ev| {
        let text = event_target_value(&ev);
        let text = text.trim();
        if text.is_empty() {
            edit(&|config| target.set_count(config, None));
        } else if let Ok(n) = text.parse::<usize>() {
            edit(&|config| target.set_count(config, Some(n)));
        }
    };
    view! {
        <input
            type="number"
            step="1"
            min="0"
            class="count"
            placeholder="the rest"
            prop:value=count
            on:change=on_count
        />
    }
}
