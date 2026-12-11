//! The properties modal: general settings, plus a tab for the loaded
//! configuration when there is one.

use leptos::prelude::*;

use crate::Loaded;

/// Settings that belong to the app rather than to a configuration.
#[derive(Clone, Default)]
pub struct Settings {
    /// The model an agent uses when its configuration names none. Nothing
    /// reads it yet: it is here for the first agents that call a model.
    pub default_model: String,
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
                aria-label="Properties"
                on:click=|ev| ev.stop_propagation()
                on:keydown=move |ev| {
                    if ev.key() == "Escape" {
                        close()
                    }
                }
            >
                <header>
                    <h2>"Properties"</h2>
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
    view! {
        <label class="field">
            <span>"Default model"</span>
            <input
                type="text"
                placeholder="e.g. claude-opus-5-5"
                prop:value=move || settings.with(|s| s.default_model.clone())
                on:input=move |ev| settings.update(|s| s.default_model = event_target_value(&ev))
            />
            <small>"Not used yet: no agent calls a model so far."</small>
        </label>
    }
}

/// What the loaded configuration holds. Read-only for now; settings that
/// depend on the configuration will go here.
#[component]
fn Configuration(loaded: RwSignal<Option<Loaded>>) -> impl IntoView {
    move || {
        loaded.get().map(|Loaded { file, config }| {
            let rows = config
                .agents
                .into_iter()
                .map(|(name, agent)| {
                    let thoughts = agent
                        .thoughts
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                    view! {
                        <tr>
                            <td>{name}</td>
                            <td>{agent.kind}</td>
                            <td><code>{thoughts}</code></td>
                        </tr>
                    }
                })
                .collect_view();
            view! {
                <p>"From " <code>{file}</code></p>
                <table>
                    <thead>
                        <tr><th>"Agent"</th><th>"Kind"</th><th>"Starting thoughts"</th></tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            }
        })
    }
}
