//! The model picker: an endpoint, then a model it offers, from the desktop
//! app's model discovery.
//!
//! The endpoints are loaded once, into the [`Catalog`] in the context. A
//! model list comes back at once, as cached; when the desktop app fetches
//! a fresh one in the background, it says so, and every picker asks
//! again.

use std::collections::BTreeMap;

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::tauri;

/// An OpenAI-compatible API: its base URL and the name of its API key.
/// The desktop app's `model_discovery::Endpoint`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    /// The URL every path of the API is under.
    pub base_url: String,
    /// The keychain entry, or environment variable, that holds the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_name: Option<String>,
    /// Headers sent with every request, beyond the key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// A model on an endpoint, as a configuration names it. The desktop app's
/// `model_discovery::ModelSpec`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    /// Where the model is.
    pub endpoint: Endpoint,
    /// The model's id there.
    pub model: String,
}

/// An endpoint to choose from, by name.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Choice {
    /// The name the registry gives it.
    pub name: String,
    /// The endpoint.
    pub endpoint: Endpoint,
}

/// A model an endpoint offers.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Offered {
    id: String,
    name: String,
}

/// What an endpoint offers, as the desktop app has it cached.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Offer {
    models: Vec<Offered>,
    refreshing: bool,
    error: Option<String>,
}

/// What every picker shares: the endpoints, and a count of the model
/// lists fetched, which changes when a fresh list arrives.
#[derive(Clone, Copy)]
pub struct Catalog {
    /// The endpoints to choose from.
    pub endpoints: RwSignal<Vec<Choice>>,
    /// Goes up each time the desktop app fetches a model list.
    pub refreshed: RwSignal<u64>,
}

impl Catalog {
    /// An empty catalog, which [`Catalog::load`] fills.
    pub fn new() -> Self {
        Self {
            endpoints: RwSignal::new(Vec::new()),
            refreshed: RwSignal::new(0),
        }
    }

    /// Asks the desktop app for the endpoints.
    pub async fn load(self) {
        match tauri::invoke::<Vec<Choice>>("endpoints").await {
            Ok(endpoints) => self.endpoints.set(endpoints),
            Err(e) => leptos::logging::error!("{e}"),
        }
    }
}

/// An endpoint and a model on it. `value` is the model shown;
/// `on_change` gets the reader's choice. Unless `required`, the reader
/// can choose no model, which reads as `unset`.
#[component]
pub fn ModelPicker(
    /// The model chosen now, if any.
    #[prop(into)]
    value: Signal<Option<ModelSpec>>,
    /// Called with the reader's choice.
    #[prop(into)]
    on_change: Callback<Option<ModelSpec>>,
    /// Whose model it is, for assistive technology.
    #[prop(into)]
    whose: String,
    /// What no model reads as, such as "From defaults".
    #[prop(into)]
    unset: String,
    /// Whether a model must be chosen once one is.
    #[prop(optional)]
    required: bool,
    /// Where to keep the endpoint shown, which may be chosen before a
    /// model is, for another part of the window to see.
    #[prop(optional)]
    endpoint: RwSignal<Option<Endpoint>>,
) -> impl IntoView {
    let catalog = expect_context::<Catalog>();
    endpoint.set(value.get_untracked().map(|spec| spec.endpoint));
    Effect::new(move || {
        if let Some(spec) = value.get() {
            endpoint.set(Some(spec.endpoint));
        }
    });
    let offer = LocalResource::new(move || {
        let endpoint = endpoint.get();
        catalog.refreshed.track();
        async move {
            let Some(endpoint) = endpoint else {
                return Offer::default();
            };
            tauri::invoke_with::<Offer>("models", &json!({ "endpoint": endpoint }))
                .await
                .unwrap_or_else(|error| Offer {
                    error: Some(error),
                    ..Offer::default()
                })
        }
    });

    let endpoint_options = move || {
        let shown = endpoint.get();
        let mut choices = catalog.endpoints.get();
        if let Some(shown) = &shown
            && !choices.iter().any(|choice| choice.endpoint == *shown)
        {
            choices.push(Choice {
                name: shown.base_url.clone(),
                endpoint: shown.clone(),
            });
        }
        choices
            .into_iter()
            .map(|choice| {
                let selected = shown.as_ref() == Some(&choice.endpoint);
                view! {
                    <option value=choice.endpoint.base_url.clone() prop:selected=selected>
                        {choice.name}
                    </option>
                }
            })
            .collect_view()
    };
    let choose_endpoint = move |ev| {
        let url = event_target_value(&ev);
        if url.is_empty() {
            endpoint.set(None);
            on_change.run(None);
            return;
        }
        let chosen = catalog
            .endpoints
            .with(|choices| {
                choices
                    .iter()
                    .find(|choice| choice.endpoint.base_url == url)
                    .map(|choice| choice.endpoint.clone())
            })
            .unwrap_or(Endpoint {
                base_url: url,
                key_name: None,
                headers: BTreeMap::new(),
            });
        endpoint.set(Some(chosen));
    };

    let model_options = move || {
        let current = value
            .get()
            .filter(|spec| Some(&spec.endpoint) == endpoint.get().as_ref())
            .map(|spec| spec.model);
        let mut models = offer.get().map(|offer| offer.models).unwrap_or_default();
        if let Some(id) = &current
            && !models.iter().any(|model| model.id == *id)
        {
            models.insert(
                0,
                Offered {
                    id: id.clone(),
                    name: id.clone(),
                },
            );
        }
        let none = view! {
            <option value="" disabled=true prop:selected=current.is_none()>
                "Choose a model…"
            </option>
        };
        let models = models
            .into_iter()
            .map(|model| {
                let selected = current.as_ref() == Some(&model.id);
                view! {
                    <option value=model.id prop:selected=selected>
                        {model.name}
                    </option>
                }
            })
            .collect_view();
        (none, models)
    };
    let choose_model = move |ev| {
        let id = event_target_value(&ev);
        if let Some(endpoint) = endpoint.get_untracked()
            && !id.is_empty()
        {
            on_change.run(Some(ModelSpec {
                endpoint,
                model: id,
            }));
        }
    };

    let status = move || {
        let offer = offer.get()?;
        if offer.refreshing {
            Some("Fetching the model list…".to_string())
        } else {
            offer
                .error
                .map(|e| format!("Could not list the models: {e}"))
        }
    };

    let model_label = format!("Model, {whose}");
    view! {
        <span class="picker">
            <select aria-label=format!("Endpoint, {whose}") on:change=choose_endpoint>
                <option value="" disabled=required prop:selected=move || endpoint.with(Option::is_none)>
                    {unset}
                </option>
                {endpoint_options}
            </select>
            <Show when=move || endpoint.with(Option::is_some)>
                <select aria-label=model_label.clone() on:change=choose_model>
                    {model_options}
                </select>
            </Show>
            {move || status().map(|s| view! { <small>{s}</small> })}
        </span>
    }
}

/// Takes an API key for `endpoint`, if it needs one, and puts it in the
/// keychain at once. The key is never read back, so whether there is one
/// already is not said: reading it can make macOS ask for a password.
#[component]
pub fn KeyField(
    /// The endpoint the key is for.
    #[prop(into)]
    endpoint: Signal<Option<Endpoint>>,
) -> impl IntoView {
    let input = NodeRef::<leptos::html::Input>::new();
    let message = RwSignal::new(None::<Result<(), String>>);
    let needed = Memo::new(move |_| endpoint.get().filter(|e| e.key_name.is_some()));
    // What was said about another endpoint's key.
    Effect::new(move || {
        needed.track();
        message.set(None);
    });
    let save = move || {
        let (Some(endpoint), Some(input)) = (needed.get_untracked(), input.get_untracked()) else {
            return;
        };
        let args = json!({ "endpoint": endpoint, "key": input.value() });
        leptos::task::spawn_local(async move {
            let result = tauri::invoke_with::<()>("save_key", &args).await;
            if result.is_ok() {
                input.set_value("");
            }
            // The window may be closed by now.
            message.try_set(Some(result));
        });
    };
    view! {
        <Show when=move || needed.with(Option::is_some)>
            <div class="field">
                <label for="api-key">"API key"</label>
                <span class="key">
                    <input
                        id="api-key"
                        type="password"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="Paste a key"
                        node_ref=input
                        on:keydown=move |ev| {
                            if ev.key() == "Enter" && !ev.meta_key() && !ev.ctrl_key() {
                                save();
                            }
                        }
                    />
                    <button id="save-key" on:click=move |_| save()>
                        "Save key"
                    </button>
                    <span role="status">
                        {move || {
                            message
                                .get()
                                .map(|result| match result {
                                    Ok(()) => view! { <small>"Saved in the keychain."</small> }.into_any(),
                                    Err(e) => view! { <small class="error">{e}</small> }.into_any(),
                                })
                        }}
                    </span>
                </span>
                <small>
                    "Kept in your system's keychain, never in a configuration or a log. Saving replaces the key there now, if any."
                </small>
            </div>
        </Show>
    }
}
