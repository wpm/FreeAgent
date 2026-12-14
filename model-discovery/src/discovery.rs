//! The front door: settings, catalog and storage together.

use crate::{Catalog, Endpoint, Settings, Storage};

/// What a model picker stands on: the user's [`Settings`], a [`Catalog`]
/// of what each endpoint offers, and the [`Storage`] that keeps both
/// between runs.
///
/// Opening one loads the settings and the saved catalog. Changes to the
/// settings are kept only once [`ModelDiscovery::save_settings`] is
/// called, and fetched lists once [`ModelDiscovery::save_catalog`] is.
///
/// ```no_run
/// use model_discovery::{Catalog, Files, Http, ModelDiscovery, secret::Environment};
///
/// # async fn example() -> anyhow::Result<()> {
/// let storage = Files::for_app("my-app").expect("a config folder");
/// let catalog = Catalog::new(Http::new(Environment), Catalog::DEFAULT_TTL);
/// let discovery = ModelDiscovery::open(storage, catalog)?;
/// let anthropic = discovery.endpoint("anthropic").expect("a built-in endpoint");
/// let listing = discovery.catalog().refresh(anthropic).await;
/// for model in listing.models.iter() {
///     println!("{}", model.display_name());
/// }
/// discovery.save_catalog()?;
/// # Ok(())
/// # }
/// ```
pub struct ModelDiscovery<S> {
    storage: S,
    settings: Settings,
    catalog: Catalog,
}

impl<S: Storage> ModelDiscovery<S> {
    /// Load the settings from `storage`, and put the lists it saved into
    /// `catalog`.
    ///
    /// # Errors
    ///
    /// When `storage` cannot load the settings or the catalog.
    pub fn open(storage: S, catalog: Catalog) -> anyhow::Result<Self> {
        let settings = storage.load_settings()?;
        catalog.restore(storage.load_catalog()?);
        Ok(Self {
            storage,
            settings,
            catalog,
        })
    }

    /// The user's endpoints and recent choices.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The settings, to change. Save them with
    /// [`ModelDiscovery::save_settings`].
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// The catalog: clone it to share it with a background task or
    /// another thread.
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// The storage the settings and the catalog are kept in.
    pub fn storage(&self) -> &S {
        &self.storage
    }

    /// The endpoint named `name` in the settings' registry.
    pub fn endpoint(&self, name: &str) -> Option<&Endpoint> {
        self.settings.endpoints.get(name)
    }

    /// Keep the settings as they are now.
    ///
    /// # Errors
    ///
    /// When the storage cannot write them.
    pub fn save_settings(&self) -> anyhow::Result<()> {
        self.storage.save_settings(&self.settings)
    }

    /// Keep every list the catalog has fetched.
    ///
    /// # Errors
    ///
    /// When the storage cannot write them.
    pub fn save_catalog(&self) -> anyhow::Result<()> {
        self.storage.save_catalog(&self.catalog.snapshot())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::future::BoxFuture;

    use super::*;
    use crate::{Endpoint, Fetch, FetchError, Memory, ModelInfo, ModelSpec};

    struct Fixed;

    impl Fetch for Fixed {
        fn fetch(&self, _: &Endpoint) -> BoxFuture<'static, Result<Vec<ModelInfo>, FetchError>> {
            Box::pin(async { Ok(vec![ModelInfo::new("m")]) })
        }
    }

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[tokio::test]
    async fn what_is_saved_comes_back_when_the_storage_is_opened_again() {
        let mut discovery =
            ModelDiscovery::open(Memory::default(), Catalog::new(Fixed, DAY)).unwrap();
        let endpoint = discovery.endpoint("anthropic").unwrap().clone();
        let fetched = discovery.catalog().refresh(&endpoint).await;
        let spec = ModelSpec {
            endpoint: endpoint.clone(),
            model: "m".into(),
        };
        discovery.settings_mut().recent.remember(spec.clone());
        discovery.save_settings().unwrap();
        discovery.save_catalog().unwrap();

        let ModelDiscovery { storage, .. } = discovery;
        let again = ModelDiscovery::open(storage, Catalog::new(Fixed, DAY)).unwrap();
        assert_eq!(again.settings().recent.last(), Some(&spec));
        let listing = again.catalog().listing(&endpoint);
        assert_eq!(listing.models, fetched.models);
        assert_eq!(listing.fetched_at, fetched.fetched_at);
    }
}
