//! The model picker's back end, from [`model_discovery`]: the endpoints
//! to choose from, the models each offers, and the app's default model.
//!
//! Model lists come from the catalog at once, as cached. A list that is
//! stale, and not yet checked in this run, is fetched in the background;
//! when the fetch ends the catalog is saved and [`REFRESHED`] tells the
//! window to ask again.
//!
//! The default model is the last model chosen as the default: the first
//! of model discovery's recent choices, kept in Free Agent's
//! `models.yaml`. Only the default-model picker adds to the recent
//! choices, so they stay the history of the default.

use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::Context as _;
use model_discovery::secret::{Keychain, Store};
use model_discovery::{Catalog, Endpoint, Files, Http, ModelDiscovery, ModelSpec};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

/// A model list was fetched, with the [`Endpoint`] it is for.
pub const REFRESHED: &str = "models-refreshed";

/// Free Agent's model discovery, or why it could not be opened.
pub struct Models(Result<Mutex<ModelDiscovery<Files>>, String>);

impl Models {
    /// Opens Free Agent's settings and catalog, with keys from its
    /// keychain. A failure is kept, and every command reports it.
    pub fn open() -> Self {
        let opened = || -> anyhow::Result<_> {
            let storage = free_agent::models::storage()
                .context("this platform has no folder for settings")?;
            let catalog = Catalog::new(
                Http::new(free_agent::models::keychain()),
                Catalog::DEFAULT_TTL,
            );
            ModelDiscovery::open(storage, catalog)
        };
        Self(
            opened()
                .map(Mutex::new)
                .map_err(|e| format!("Could not open the model settings: {e:#}")),
        )
    }

    fn discovery(&self) -> Result<&Mutex<ModelDiscovery<Files>>, String> {
        self.0.as_ref().map_err(Clone::clone)
    }

    /// The default model, if one was chosen and the settings opened.
    pub fn default_model(&self) -> Option<ModelSpec> {
        let discovery = self.discovery().ok()?.lock().unwrap();
        discovery.settings().recent.last().cloned()
    }
}

/// An endpoint to choose from, by the name the registry gives it.
#[derive(Serialize)]
pub struct Choice {
    name: String,
    endpoint: Endpoint,
}

/// A model an endpoint offers.
#[derive(Serialize)]
pub struct Offered {
    id: String,
    /// The provider's name for people, or the id.
    name: String,
}

/// What an endpoint offers, as cached now.
#[derive(Serialize)]
pub struct Offer {
    models: Vec<Offered>,
    /// Whether a fresh list is being fetched.
    refreshing: bool,
    /// Why the last fetch failed, if it did.
    error: Option<String>,
}

/// The endpoints to choose from, by name.
#[tauri::command]
pub fn endpoints(models: State<'_, Models>) -> Result<Vec<Choice>, String> {
    let discovery = models.discovery()?.lock().unwrap();
    Ok(discovery
        .settings()
        .endpoints
        .entries()
        .map(|entry| Choice {
            name: entry.name.to_string(),
            endpoint: entry.endpoint.clone(),
        })
        .collect())
}

/// The models `endpoint` offers, as cached. A stale list not yet checked
/// in this run is fetched in the background, and [`REFRESHED`] says when
/// it arrives.
#[tauri::command]
pub fn models(
    app: AppHandle,
    models: State<'_, Models>,
    endpoint: Endpoint,
) -> Result<Offer, String> {
    let catalog = models.discovery()?.lock().unwrap().catalog().clone();
    let listing = catalog.listing(&endpoint);
    let fetch = listing.check.is_none()
        && !listing.refreshing
        && listing.is_stale(catalog.ttl(), SystemTime::now());
    if fetch {
        refresh(app, &catalog, endpoint);
    }
    Ok(Offer {
        models: listing
            .models
            .iter()
            .map(|model| Offered {
                id: model.id.clone(),
                name: model.display_name().to_string(),
            })
            .collect(),
        refreshing: fetch || listing.refreshing,
        error: listing.error().map(ToString::to_string),
    })
}

/// Fetches the models `endpoint` offers in the background, saves the
/// catalog, and tells the window.
fn refresh(app: AppHandle, catalog: &Catalog, endpoint: Endpoint) {
    let refresh = catalog.refresh(&endpoint);
    tauri::async_runtime::spawn(async move {
        refresh.await;
        let models = app.state::<Models>();
        if let Ok(discovery) = models.discovery()
            && let Err(e) = discovery.lock().unwrap().save_catalog()
        {
            eprintln!("Could not save the model catalog: {e:#}");
        }
        let _ = app.emit(REFRESHED, &endpoint);
    });
}

/// Puts `key` in the OS keychain as `endpoint`'s API key, replacing any
/// there, and fetches the endpoint's models with it. A key that the
/// endpoint refuses is saved all the same, and the model list says so.
#[tauri::command]
pub async fn save_key(
    app: AppHandle,
    models: State<'_, Models>,
    endpoint: Endpoint,
    key: SecretString,
) -> Result<(), String> {
    let catalog = models.discovery()?.lock().unwrap().catalog().clone();
    store(&free_agent::models::keychain(), &endpoint, &key)?;
    refresh(app, &catalog, endpoint);
    Ok(())
}

fn store<S: Store>(
    keychain: &Keychain<S>,
    endpoint: &Endpoint,
    key: &SecretString,
) -> Result<(), String> {
    let Some(name) = &endpoint.key_name else {
        return Err("This endpoint needs no API key.".into());
    };
    // A pasted key often brings a line break or a space along.
    let key = key.expose_secret().trim();
    if key.is_empty() {
        return Err("Paste an API key first.".into());
    }
    keychain
        .store(name, &key.into())
        .map_err(|e| format!("Could not save the key: {e:#}"))
}

/// The model actors use when neither their settings nor the
/// configuration's defaults name one.
#[tauri::command]
pub fn default_model(models: State<'_, Models>) -> Option<ModelSpec> {
    models.default_model()
}

/// Makes `model` the default model, and saves it.
#[tauri::command]
pub fn set_default_model(models: State<'_, Models>, model: ModelSpec) -> Result<(), String> {
    let mut discovery = models.discovery()?.lock().unwrap();
    discovery.settings_mut().recent.remember(model);
    discovery
        .save_settings()
        .map_err(|e| format!("Could not save the default model: {e:#}"))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use model_discovery::secret::{KeyName, Keys};

    use super::*;

    /// A keychain with room for one key.
    #[derive(Default)]
    struct One(Mutex<Option<(KeyName, SecretString)>>);

    impl Store for One {
        fn read(&self, name: &KeyName) -> anyhow::Result<Option<SecretString>> {
            let held = self.0.lock().unwrap().clone();
            Ok(held.filter(|(held, _)| held == name).map(|(_, key)| key))
        }

        fn write(&self, name: &KeyName, key: &SecretString) -> anyhow::Result<()> {
            *self.0.lock().unwrap() = Some((name.clone(), key.clone()));
            Ok(())
        }

        fn delete(&self, _: &KeyName) -> anyhow::Result<()> {
            unimplemented!()
        }
    }

    fn endpoint(yaml: &str) -> Endpoint {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    #[test]
    fn a_pasted_key_is_stored_trimmed_under_the_endpoints_name() {
        let keychain = Keychain(One::default());
        let endpoint = endpoint("{ base_url: https://example.com/v1, key_name: AN_API_KEY }");
        store(&keychain, &endpoint, &" sk-1\n".into()).unwrap();
        let name = "AN_API_KEY".parse().unwrap();
        let key = keychain.key(&name).unwrap().unwrap();
        assert_eq!(key.expose_secret(), "sk-1");

        assert!(store(&keychain, &endpoint, &" ".into()).is_err());
        let key = keychain.key(&name).unwrap().unwrap();
        assert_eq!(key.expose_secret(), "sk-1", "an empty key replaces none");
    }

    #[test]
    fn an_endpoint_without_a_key_takes_none() {
        let endpoint = endpoint("base_url: http://localhost:11434/v1");
        assert!(store(&Keychain(One::default()), &endpoint, &"sk-1".into()).is_err());
    }
}
