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
use model_discovery::{Catalog, Endpoint, Files, Http, ModelDiscovery, ModelSpec};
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
/// it arrives. A configuration's endpoint may lack headers the list needs,
/// so the registry completes it first.
#[tauri::command]
pub fn models(
    app: AppHandle,
    models: State<'_, Models>,
    endpoint: Endpoint,
) -> Result<Offer, String> {
    let (catalog, endpoint) = {
        let discovery = models.discovery()?.lock().unwrap();
        let endpoint = discovery.settings().endpoints.complete(&endpoint);
        (discovery.catalog().clone(), endpoint)
    };
    let listing = catalog.listing(&endpoint);
    let fetch = listing.check.is_none()
        && !listing.refreshing
        && listing.is_stale(catalog.ttl(), SystemTime::now());
    if fetch {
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
