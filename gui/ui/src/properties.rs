//! The Settings window, a modal: general settings, plus two tabs for the
//! loaded configuration when there is one, for its actors and its prompts.
//!
//! Its fields edit a [`Draft`], which all the tabs share. Apply puts the
//! draft in place of what the next run uses; Cancel, or Escape, drops it.

use free_agent_types::Config;
use leptos::ev::KeyboardEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::keyboard::{self, OVER};
use crate::picker::{KeyField, ModelPicker, ModelSpec};
use crate::target::{Row, editable, rows, tidy, users};
use crate::tauri;
use crate::{Default as BuiltIn, Loaded, save};

/// Settings that belong to the app rather than to a configuration.
#[derive(Clone, Default)]
pub struct Settings {
    /// The model an actor uses when neither its settings nor the
    /// configuration's defaults name one. The desktop app keeps it.
    pub default_model: Option<ModelSpec>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    General,
    Configuration,
    Prompts,
}

impl Tab {
    fn id(self) -> &'static str {
        match self {
            Tab::General => "tab-general",
            Tab::Configuration => "tab-configuration",
            Tab::Prompts => "tab-prompts",
        }
    }
}

/// Everything the window edits.
#[derive(Clone, Default, PartialEq)]
struct Draft {
    default_model: Option<ModelSpec>,
    config: Option<Config>,
}

impl Draft {
    /// What is in use now.
    fn applied(settings: RwSignal<Settings>, loaded: RwSignal<Option<Loaded>>) -> Self {
        Self {
            default_model: settings.with(|s| s.default_model.clone()),
            config: loaded.with(|l| l.as_ref().map(|l| l.config.clone())),
        }
    }

    /// Whether what `tab` edits differs between this and `other`.
    fn differs(&self, other: &Self, tab: Tab) -> bool {
        let prompts = |draft: &Self| draft.config.as_ref().map(|c| c.prompts.clone());
        let rest = |draft: &Self| {
            draft.config.clone().map(|mut config| {
                config.prompts.clear();
                config
            })
        };
        match tab {
            Tab::General => self.default_model != other.default_model,
            Tab::Configuration => rest(self) != rest(other),
            Tab::Prompts => prompts(self) != prompts(other),
        }
    }

    /// The names of the prompts that differ between this and `other`.
    fn edited_prompts(&self, other: &Self) -> Vec<String> {
        let (Some(config), Some(other)) = (&self.config, &other.config) else {
            return Vec::new();
        };
        let edited = |(name, text): &(&String, &String)| other.prompts.get(*name) != Some(*text);
        let edited = config.prompts.iter().filter(edited);
        edited.map(|(name, _)| name.clone()).collect()
    }
}

/// The one of `defaults` that `config` is based on, under the name `config`
/// has now, unless `config` is no different.
fn restored(config: &Config, defaults: &[BuiltIn]) -> Option<Config> {
    let id = config.based_on.as_ref()?;
    let mut restored = defaults.iter().find(|d| d.id == *id)?.config.clone();
    restored.name.clone_from(&config.name);
    (restored != *config).then_some(restored)
}

/// The number typed in a field, kept whole if it is.
fn number(text: &str) -> Option<Value> {
    let number = text.parse::<u64>().map(Value::from).ok();
    number.or_else(|| Some(json!(text.parse::<f64>().ok().filter(|n| n.is_finite())?)))
}

#[component]
pub fn Properties(
    settings: RwSignal<Settings>,
    loaded: RwSignal<Option<Loaded>>,
    /// The configurations that come with the app.
    defaults: RwSignal<Vec<BuiltIn>>,
    /// Cleared to close the modal.
    open: RwSignal<bool>,
) -> impl IntoView {
    let applied = Memo::new(move |_| Draft::applied(settings, loaded));
    let draft = RwSignal::new(applied.get_untracked());
    let changed = move |tab| draft.with(|d| applied.with(|a| d.differs(a, tab)));
    let dirty = Memo::new(move |_| draft.with(|d| applied.with(|a| d != a)));
    let tab = RwSignal::new(Tab::General);
    let message = RwSignal::new(None::<Result<String, String>>);
    // Where the focus was when the window asked whether to drop edits.
    let asking = RwSignal::new(false);
    let asked_from = StoredValue::new_local(None::<web_sys::HtmlElement>);

    let edit = Callback::new(move |change: Edit| {
        draft.update(|draft| change(draft));
        message.set(None);
    });

    let tabs = move || {
        let mut tabs = vec![(Tab::General, "General".to_owned())];
        if let Some(title) = loaded.with(|l| l.as_ref().map(Loaded::title)) {
            tabs.push((Tab::Configuration, title));
            tabs.push((Tab::Prompts, "Prompts".to_owned()));
        }
        tabs
    };

    let apply = move || {
        if !dirty.get_untracked() {
            return;
        }
        let (new, old) = (draft.get_untracked(), applied.get_untracked());
        // The button turns gray, and must not take the focus with it.
        if keyboard::focused().is_some_and(|e| e.id() == "apply") {
            keyboard::focus("#cancel");
        }
        spawn_local(async move {
            let result = send(&new, &old, settings, loaded).await;
            // The window may be closed by now.
            message.try_set(Some(result.map(|()| "Applied to the next run.".to_owned())));
        });
    };
    let close = move || open.set(false);
    let cancel = move || {
        // Only text takes long enough to write to be worth a question.
        if changed(Tab::Prompts) {
            asked_from.set_value(keyboard::focused());
            asking.set(true);
        } else {
            close();
        }
    };
    let keep = move || {
        asking.set(false);
        // Once the window can have the focus again.
        request_animation_frame(move || {
            if let Some(Some(element)) = asked_from.try_get_value() {
                let _ = element.focus();
            }
        });
    };
    let save = move |elsewhere: bool| {
        spawn_local(async move {
            let Some(result) = save(loaded, elsewhere).await else {
                return;
            };
            // Save is gray now, and must not take the focus with it.
            if result.is_ok()
                && keyboard::focused().is_none_or(|e| ["", "save"].contains(&&*e.id()))
            {
                keyboard::focus("#cancel");
            }
            message.try_set(Some(result));
        });
    };
    let can_save = move || !dirty.get() && loaded.with(|l| l.as_ref().is_some_and(Loaded::unsaved));

    // The default the configuration is based on, unless the draft is it.
    let original = Memo::new(move |_| {
        draft.with(|d| {
            let config = d.config.as_ref()?;
            defaults.with(|defaults| restored(config, defaults))
        })
    });
    // How often the fields were filled in anew. They are drawn only then,
    // as they already show what is typed in them.
    let drawn = RwSignal::new(0);
    let restore = move |_| {
        let Some(config) = original.get_untracked() else {
            return;
        };
        edit.run(Box::new(move |draft| draft.config = Some(config.clone())));
        drawn.update(|n| *n += 1);
        // This button is gray now. Apply is the next step, if there is one.
        request_animation_frame(|| {
            keyboard::focus("#cancel");
            keyboard::focus("#apply:enabled");
        });
    };

    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        // Keys that end or drop what an input method is composing are its.
        if ev.is_composing() {
            return;
        }
        match ev.key().as_str() {
            "Escape" => {
                ev.prevent_default();
                untrack(|| if asking.get() { keep() } else { cancel() });
            }
            "Enter" if (ev.meta_key() || ev.ctrl_key()) && !asking.get_untracked() => {
                ev.prevent_default();
                apply();
            }
            _ => {}
        }
    });
    on_cleanup(move || keys.remove());
    Effect::new(move || request_animation_frame(|| keyboard::focus("#tab-general")));

    // The arrows, Home and End go from tab to tab; Tab goes into the one shown.
    let tab_keys = move |ev: KeyboardEvent| {
        let tabs: Vec<Tab> = untrack(tabs).into_iter().map(|(tab, _)| tab).collect();
        let at = tabs.iter().position(|t| *t == tab.get_untracked());
        let (at, count) = (at.unwrap_or(0), tabs.len());
        let to = match ev.key().as_str() {
            "ArrowRight" => (at + 1) % count,
            "ArrowLeft" => (at + count - 1) % count,
            "Home" => 0,
            "End" => count - 1,
            _ => return,
        };
        ev.prevent_default();
        tab.set(tabs[to]);
        keyboard::focus(&format!("#{}", tabs[to].id()));
    };
    let tab_button = move |(which, label): (Tab, String)| {
        let selected = move || tab.get() == which;
        view! {
            <button
                role="tab"
                id=which.id()
                class:selected=selected
                aria-selected=move || selected().to_string()
                aria-controls="settings-panel"
                tabindex=move || if selected() { "0" } else { "-1" }
                on:click=move |_| tab.set(which)
            >
                <span class="label">{label}</span>
                {move || {
                    changed(which)
                        .then(|| view! { <span class="dot" role="img" aria-label="has changes"></span> })
                }}
            </button>
        }
    };

    view! {
        <div class=format!("backdrop {OVER}") inert=move || asking.get()>
            <div class="modal settings" role="dialog" aria-modal="true" aria-labelledby="settings-title">
                <h2 id="settings-title">"Settings"</h2>
                <nav role="tablist" aria-label="Settings" on:keydown=tab_keys>
                    {move || tabs().into_iter().map(tab_button).collect_view()}
                </nav>
                <section
                    role="tabpanel"
                    id="settings-panel"
                    aria-labelledby=move || tab.get().id()
                >
                    {move || match (drawn.track(), tab.get()).1 {
                        Tab::General => view! { <General draft=draft edit=edit /> }.into_any(),
                        Tab::Configuration => {
                            view! { <Configuration draft=draft edit=edit /> }.into_any()
                        }
                        Tab::Prompts => {
                            view! { <Prompts draft=draft applied=applied edit=edit /> }.into_any()
                        }
                    }}
                </section>
                <footer>
                    <Show when=move || loaded.with(Option::is_some)>
                        <button
                            id="save"
                            title="Write the applied configuration to its file (its comments are lost)"
                            disabled=move || !can_save()
                            on:click=move |_| save(false)
                        >
                            "Save"
                        </button>
                        <button
                            id="save-as"
                            title="Write the applied configuration to a new file"
                            disabled=move || dirty.get()
                            on:click=move |_| save(true)
                        >
                            "Save As…"
                        </button>
                        <button
                            id="restore"
                            title="Put back the default configuration this one is based on"
                            disabled=move || original.with(Option::is_none)
                            on:click=restore
                        >
                            "Restore defaults"
                        </button>
                    </Show>
                    <span class="message" role="status">
                        {move || match message.get() {
                            Some(Ok(text)) => view! { <small>{text}</small> }.into_any(),
                            Some(Err(e)) => view! { <small class="error">{e}</small> }.into_any(),
                            None if dirty.get() => {
                                view! { <small>"Changes not applied yet"</small> }.into_any()
                            }
                            None => ().into_any(),
                        }}
                    </span>
                    <button id="cancel" on:click=move |_| untrack(cancel)>
                        "Cancel"
                    </button>
                    <button
                        id="apply"
                        class="primary"
                        disabled=move || !dirty.get()
                        on:click=move |_| apply()
                    >
                        "Apply"
                    </button>
                </footer>
            </div>
        </div>
        <Show when=move || asking.get()>
            <Discard
                prompts=draft.with_untracked(|d| applied.with_untracked(|a| d.edited_prompts(a)))
                more=untrack(|| changed(Tab::General) || changed(Tab::Configuration))
                on_keep=keep
                on_discard=close
            />
        </Show>
    }
}

/// Puts what differs between `new` and `old` to use: in the desktop app,
/// then here.
async fn send(
    new: &Draft,
    old: &Draft,
    settings: RwSignal<Settings>,
    loaded: RwSignal<Option<Loaded>>,
) -> Result<(), String> {
    if new.default_model != old.default_model
        && let Some(model) = &new.default_model
    {
        tauri::invoke_with::<()>("set_default_model", &json!({ "model": model })).await?;
        settings.update(|s| s.default_model = Some(model.clone()));
    }
    if new.config != old.config
        && let Some(config) = &new.config
    {
        let args = json!({ "config": config });
        let edited = tauri::invoke_with::<bool>("set_config", &args).await?;
        loaded.update(|loaded| {
            if let Some(loaded) = loaded {
                loaded.config = config.clone();
                loaded.edited = edited;
            }
        });
    }
    Ok(())
}

/// A change to the draft.
type Edit = Box<dyn Fn(&mut Draft) + Send + Sync>;

/// A change to the draft's configuration.
fn in_config(change: impl Fn(&mut Config) + Send + Sync + 'static) -> Edit {
    Box::new(move |draft| {
        if let Some(config) = &mut draft.config {
            change(config);
        }
    })
}

/// Asks whether to drop edits to `prompts`, and to `more` than prompts.
#[component]
fn Discard(
    prompts: Vec<String>,
    more: bool,
    on_keep: impl Fn() + 'static,
    on_discard: impl Fn() + 'static,
) -> impl IntoView {
    Effect::new(move || request_animation_frame(|| keyboard::focus("#keep")));
    view! {
        <div class=format!("backdrop {OVER}")>
            <div
                class="modal"
                role="alertdialog"
                aria-modal="true"
                aria-labelledby="discard-title"
                aria-describedby="discard-text"
            >
                <h2 id="discard-title">"Discard your prompt edits?"</h2>
                <p id="discard-text">
                    "Not applied yet: " {prompts.join(", ")} "."
                    {more.then_some(" Your other changes will be lost too.")}
                </p>
                <footer>
                    <span class="message"></span>
                    <button id="keep" on:click=move |_| on_keep()>
                        "Keep editing"
                    </button>
                    <button on:click=move |_| on_discard()>"Discard"</button>
                </footer>
            </div>
        </div>
    }
}

#[component]
fn General(draft: RwSignal<Draft>, edit: Callback<Edit>) -> impl IntoView {
    let choose = move |model: Option<ModelSpec>| {
        if model.is_some() {
            edit.run(Box::new(move |draft| draft.default_model = model.clone()));
        }
    };
    let endpoint = RwSignal::new(None);
    view! {
        <div class="field">
            <span>"Default model"</span>
            <ModelPicker
                value=Signal::derive(move || draft.with(|d| d.default_model.clone()))
                on_change=choose
                whose="default"
                unset="None chosen"
                required=true
                endpoint=endpoint
            />
            <small>
                "For actors whose configuration names no model, in their settings or in defaults:."
            </small>
        </div>
        <KeyField endpoint=endpoint />
    }
}

/// The model and temperature of the defaults, of the players and their
/// roles, and of each actor.
#[component]
fn Configuration(draft: RwSignal<Draft>, edit: Callback<Edit>) -> impl IntoView {
    // Drawn once, so an edit does not take the focus from its field.
    let config = draft.with_untracked(|d| d.config.clone());
    let config = config.unwrap_or_default();
    let counted = config.players.is_some();
    let row = |row: Row| {
        let Row {
            target,
            label,
            kind,
        } = row;
        let model = {
            let target = target.clone();
            Signal::derive(move || {
                draft.with(|d| {
                    let model = target.get(d.config.as_ref()?, "model")?;
                    serde_json::from_value(model.clone()).ok()
                })
            })
        };
        let on_model = {
            let target = target.clone();
            move |spec: Option<ModelSpec>| {
                let model = spec.map(|spec| serde_json::to_value(spec).unwrap_or_default());
                let target = target.clone();
                edit.run(in_config(move |config| {
                    target.set(config, "model", model.clone());
                }));
            }
        };
        let prompts = editable(&config, target.prompts(&config));
        let prompts = (!prompts.is_empty())
            .then(|| view! { <small>"Prompts: " {prompts.join(", ")}</small> });
        let count = counted.then(|| {
            let cell = target.counts().then(|| {
                let (get, set) = (target.clone(), target.clone());
                view! {
                    <NumberField
                        label=format!("Players, {label}")
                        class="count"
                        step="1"
                        placeholder="the rest"
                        value=move || {
                            let n = draft.try_with_untracked(|d| get.count(d.config.as_ref()?))??;
                            Some(n.to_string())
                        }
                        on_input=move |text: String| {
                            let count = text.parse::<usize>().ok();
                            if count.is_some() || text.is_empty() {
                                let target = set.clone();
                                edit.run(in_config(move |config| target.set_count(config, count)));
                            }
                        }
                    />
                }
            });
            view! { <td>{cell}</td> }
        });
        let (get, set) = (target.clone(), target.clone());
        view! {
            <tr>
                <td>{label.clone()} {prompts}</td>
                <td>{kind}</td>
                {count}
                <td>
                    <ModelPicker
                        value=model
                        on_change=on_model
                        whose=label.clone()
                        unset=target.otherwise()
                    />
                </td>
                <td>
                    <NumberField
                        label=format!("Temperature, {label}")
                        class="temperature"
                        step="0.1"
                        placeholder="—"
                        value=move || {
                            draft.try_with_untracked(|d| {
                                Some(get.get(d.config.as_ref()?, "temperature")?.to_string())
                            })?
                        }
                        on_input=move |text: String| {
                            let temperature = number(&text);
                            if temperature.is_some() || text.is_empty() {
                                let target = set.clone();
                                edit.run(in_config(move |config| {
                                    target.set(config, "temperature", temperature.clone());
                                }));
                            }
                        }
                    />
                </td>
            </tr>
        }
    };
    view! {
        <table>
            <thead>
                <tr>
                    <th></th>
                    <th>"Kind"</th>
                    {counted.then(|| view! { <th>"Players"</th> })}
                    <th>"Model"</th>
                    <th>"Temperature"</th>
                </tr>
            </thead>
            <tbody>{rows(&config).into_iter().map(row).collect_view()}</tbody>
        </table>
    }
}

/// A field for a number, or for none. What is typed goes to `on_input` at
/// each key, and is not written back until the field is left, or `0.`
/// would be cleared on its way to `0.5`.
#[component]
fn NumberField(
    label: String,
    class: &'static str,
    step: &'static str,
    placeholder: &'static str,
    /// What is kept now, or nothing once the window has closed.
    value: impl Fn() -> Option<String> + 'static,
    /// Called with what is typed, without the spaces around it.
    on_input: impl Fn(String) + 'static,
) -> impl IntoView {
    let shown = RwSignal::new(value().unwrap_or_default());
    view! {
        <input
            type="number"
            min="0"
            step=step
            class=class
            aria-label=label
            placeholder=placeholder
            prop:value=shown
            on:input=move |ev| on_input(event_target_value(&ev).trim().to_owned())
            on:change=move |_| {
                // Closing the window takes the field away, which is a change too.
                shown.try_set(value().unwrap_or_default());
            }
        />
    }
}

/// Every prompt the reader may change, by name, in full, with the actors
/// and roles built from it. The game's own are not among them.
#[component]
fn Prompts(draft: RwSignal<Draft>, applied: Memo<Draft>, edit: Callback<Edit>) -> impl IntoView {
    let config = draft.with_untracked(|d| d.config.clone());
    let config = config.unwrap_or_default();
    let names = editable(&config, config.prompts.keys().cloned());
    if names.is_empty() {
        return view! { <p>"This configuration has no prompts to edit."</p> }.into_any();
    }
    let field = |(i, name): (usize, String)| {
        let text = config.prompts[&name].clone();
        let users = match users(&config, &name) {
            users if users.is_empty() => "Used by nobody".to_owned(),
            users => format!("Used by {}", users.join(", ")),
        };
        // Tall enough for the whole prompt, long lines folded.
        let folded = text.lines().map(|line| 1 + line.chars().count() / 90);
        let rows = folded.sum::<usize>().max(2);
        let id = format!("prompt-{i}");
        let edited = {
            let name = name.clone();
            move || {
                let of = |d: &Draft| {
                    d.config
                        .as_ref()
                        .and_then(|c| c.prompts.get(&name).cloned())
                };
                draft.with(of) != applied.with(of)
            }
        };
        let on_input = {
            let name = name.clone();
            move |ev| {
                let (name, text) = (name.clone(), tidy(&event_target_value(&ev)));
                edit.run(in_config(move |config| {
                    config.prompts.insert(name.clone(), text.clone());
                }));
            }
        };
        view! {
            <div class="field prompt">
                <span>
                    <label for=id.clone()>
                        <code>{name}</code>
                    </label>
                    <small>{users}</small>
                    {move || edited().then(|| view! { <small class="edited">"Edited"</small> })}
                </span>
                <textarea id=id rows=rows.to_string() prop:value=text on:input=on_input></textarea>
            </div>
        }
    };
    names
        .into_iter()
        .enumerate()
        .map(field)
        .collect_view()
        .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Target;

    fn draft(yaml: &str) -> Draft {
        Draft {
            default_model: None,
            config: Some(Config::from_yaml(yaml).unwrap()),
        }
    }

    #[test]
    fn an_edit_marks_its_own_tab_until_it_is_undone() {
        let old = draft("prompts: { a: A, b: B }\nactors: { x: { kind: k, temperature: 1 } }");
        let changed = |new: &Draft| {
            [Tab::General, Tab::Configuration, Tab::Prompts].map(|tab| new.differs(&old, tab))
        };
        let mut new = old.clone();
        assert_eq!(changed(&new), [false; 3]);

        let x = Target::Actor("x".into());
        in_config(|c| {
            c.prompts.insert("b".into(), "Bee".into());
        })(&mut new);
        assert_eq!(changed(&new), [false, false, true]);
        assert_eq!(new.edited_prompts(&old), ["b"]);
        x.set(new.config.as_mut().unwrap(), "temperature", number("0.5"));
        assert_eq!(changed(&new), [false, true, true]);

        x.set(new.config.as_mut().unwrap(), "temperature", number("1"));
        in_config(|c| {
            c.prompts.insert("b".into(), "B".into());
        })(&mut new);
        assert_eq!(changed(&new), [false; 3]);
        assert!(new == old);
    }

    #[test]
    fn restoring_puts_back_everything_but_the_name() {
        let original = "based_on: game\nname: Game\nprompts: { a: A }\nactors: { x: { kind: k } }";
        let parse = |yaml: &str| serde_yaml_ng::from_str::<Config>(yaml).unwrap();
        let defaults = [BuiltIn {
            id: "game".into(),
            config: parse(original),
        }];
        assert_eq!(restored(&parse(original), &defaults), None);
        let mine = parse("based_on: game\nname: Mine\nactors: { x: { kind: k } }");
        let back = restored(&mine, &defaults).unwrap();
        assert_eq!(back.name.as_deref(), Some("Mine"));
        assert_eq!(back.prompts["a"], "A");
        assert_eq!(restored(&back, &defaults), None);
        assert_eq!(restored(&parse("actors: {}"), &defaults), None);
    }

    #[test]
    fn a_number_is_whole_if_typed_so() {
        assert_eq!(number("1"), Some(json!(1)));
        assert_eq!(number(".5"), Some(json!(0.5)));
        assert_eq!(number(""), None);
        assert_eq!(number("inf"), None);
    }
}
