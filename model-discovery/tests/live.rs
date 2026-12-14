//! Against real endpoints. These are ignored by default: run them with
//!
//! ```sh
//! cargo test -p model-discovery --test live -- --ignored
//! ```
//!
//! `anthropic` needs `ANTHROPIC_API_KEY` in the environment, or in the OS
//! keychain under the service named by `MODEL_DISCOVERY_KEYCHAIN_SERVICE`
//! (`model-discovery` when unset), and spends one output token on the
//! ping. `a_wrong_key_is_an_auth_failure` needs only the
//! network: it sends a made-up key.

use model_discovery::secret::{Keychain, os};
use model_discovery::{Catalog, Fetch, Health, Http, ModelSpec, builtin};

/// The keys to use: the OS keychain under the service named by
/// `MODEL_DISCOVERY_KEYCHAIN_SERVICE`, then the environment.
fn keys() -> Keychain<os::Os> {
    let service = std::env::var("MODEL_DISCOVERY_KEYCHAIN_SERVICE");
    os::keychain(service.as_deref().unwrap_or("model-discovery"))
}

/// List the built-in endpoint named `name`'s models through a catalog, check it is
/// healthy, then ping the first model whose id contains `prefer` (or the
/// first model).
async fn list_and_ping(name: &str, prefer: &str) {
    let endpoint = builtin()[name].clone();
    let catalog = Catalog::new(Http::new(keys()), Catalog::DEFAULT_TTL);
    let listing = catalog.refresh(&endpoint).await;
    assert_eq!(listing.health(), Health::Healthy, "{:?}", listing.error());
    assert!(!listing.models.is_empty());
    for model in listing.models.iter() {
        println!("{:40} {}", model.id, model.display_name());
    }
    let model = listing
        .models
        .iter()
        .find(|m| m.id.contains(prefer))
        .unwrap_or(&listing.models[0]);
    let spec = ModelSpec {
        endpoint,
        model: model.id.clone(),
    };
    let took = Http::new(keys()).ping(&spec).await.unwrap();
    println!("{} answered in {took:?}", spec.model);
}

#[tokio::test]
#[ignore = "needs ANTHROPIC_API_KEY and spends a token"]
async fn anthropic() {
    list_and_ping("anthropic", "haiku").await;
}

#[tokio::test]
#[ignore = "needs the network"]
async fn a_wrong_key_is_an_auth_failure() {
    use model_discovery::secret::Environment;
    let mut endpoint = builtin()["anthropic"].clone();
    endpoint.key_name = Some("MODEL_DISCOVERY_LIVE_WRONG_KEY".parse().unwrap());
    // SAFETY: no other thread of this test reads the environment.
    unsafe { std::env::set_var("MODEL_DISCOVERY_LIVE_WRONG_KEY", "sk-ant-wrong") };
    let error = Http::new(Environment).fetch(&endpoint).await.unwrap_err();
    assert_eq!(error.health(), Health::AuthFailed, "{error}");
}
