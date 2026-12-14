# model-discovery

Find the models that OpenAI-compatible LLM endpoints offer, and remember which one the user chose.

`model-discovery` is the part of a model picker below the UI. A picker is typically a panel with a **Base URL** dropdown, a **Model** dropdown and a details box; this crate supplies what each part shows, with no UI of its own. What a picker produces is a `ModelSpec`, ready to go in a configuration file:

```yaml
endpoint:
  base_url: https://api.anthropic.com/v1
  key_name: ANTHROPIC_API_KEY   # the key's name, never the key
model: claude-opus-4-1
```

| Panel part | Comes from |
|---|---|
| Base URL dropdown | `Registry::entries()`, by name, with `Origin` and the endpoint's `Listing::health()` (`has_gone_down()` is the place for a red X) |
| Model dropdown | `Catalog::listing(&endpoint).models`, at once, from cache; `Catalog::watch` says when a fresh list arrives |
| Details box | `ModelInfo::details()`: whatever the provider says beyond the id, as YAML |
| Starting choice | `Recent::last()` |

```mermaid
flowchart LR
  B["builtin.yaml (in the crate)"] --> R["Registry"]
  O["user overlay: added / removed"] --> R
  R -- endpoints --> C["Catalog (shared, Send + Sync)"]
  C -- "GET {base_url}/models (background)" --> E[("endpoint")]
  C -- "listing now, watch for fresh" --> P["picker"]
  P -- ModelSpec --> A["configuration"]
  P -- remember --> Re["Recent"]
  O & Re --> S[("Storage: settings")]
  C --> K[("Storage: catalog snapshot")]
```

## Installation

```toml
[dependencies]
model-discovery = "0.1"
```

The library is async and runs on [Tokio](https://tokio.rs). Without the default `os-keychain` feature it takes keys from the environment alone:

```toml
model-discovery = { version = "0.1", default-features = false }
```

## Quick start

```rust,no_run
use model_discovery::{Catalog, Files, Health, Http, ModelDiscovery, secret};

# async fn example() -> anyhow::Result<()> {
// Keys from the OS keychain under this app's name, then the environment.
let keys = secret::os::keychain("com.example.my-app");
let catalog = Catalog::new(Http::new(keys), Catalog::DEFAULT_TTL);
let mut discovery = ModelDiscovery::open(Files::for_app("my-app").unwrap(), catalog)?;

// The cached list comes at once; refresh fetches a fresh one.
let anthropic = discovery.endpoint("anthropic").unwrap().clone();
let listing = discovery.catalog().refresh(&anthropic).await;
if listing.health() == Health::Healthy {
    for model in listing.models.iter() {
        println!("{:40} {}", model.id, model.display_name());
    }
}
discovery.save_catalog()?;

// Choose one, and remember the choice for next time.
let spec = model_discovery::ModelSpec {
    endpoint: anthropic,
    model: listing.models[0].id.clone(),
};
println!("{}", serde_yaml_ng::to_string(&spec)?);
discovery.settings_mut().recent.remember(spec);
discovery.save_settings()?;
# Ok(())
# }
```

## Keeping state somewhere else

`Files` and `Memory` are the two `Storage` backends that come with the crate. To keep the settings and the catalog in your own store, such as a database or your application's own settings file, implement the trait:

```rust
use model_discovery::{Settings, Snapshot, Storage};

/// Keeps both as JSON strings in a store of the application's own.
struct MyStore;

impl MyStore {
    fn get(&self, _key: &str) -> Option<String> { None }
    fn put(&self, _key: &str, _value: String) {}
}

impl Storage for MyStore {
    fn load_settings(&self) -> anyhow::Result<Settings> {
        Ok(match self.get("settings") {
            Some(json) => serde_json::from_str(&json)?,
            None => Settings::default(),
        })
    }

    fn save_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        self.put("settings", serde_json::to_string(settings)?);
        Ok(())
    }

    fn load_catalog(&self) -> anyhow::Result<Snapshot> {
        Ok(match self.get("catalog") {
            Some(json) => serde_json::from_str(&json)?,
            None => Snapshot::default(),
        })
    }

    fn save_catalog(&self, snapshot: &Snapshot) -> anyhow::Result<()> {
        self.put("catalog", serde_json::to_string(snapshot)?);
        Ok(())
    }
}
```

## Command line

The crate also builds a command line program, `model-discovery`, behind the `cli` feature:

```sh
cargo install model-discovery --features cli

model-discovery endpoints                              # the built-in set, plus yours
model-discovery key set ANTHROPIC_API_KEY              # paste the key; it goes in the OS keychain
model-discovery check                                  # fetch every endpoint's list at once
model-discovery models anthropic --details             # what the provider says about each model
model-discovery select anthropic claude-opus-4-1       # remember it and print its ModelSpec
model-discovery ping anthropic claude-opus-4-1         # ask for one token, to see it answers
model-discovery add local http://localhost:8080/v1     # your own endpoint
model-discovery remove openai                          # a removed built-in one stays removed
model-discovery recent
```

It keeps its state where `Files::for_app` puts it and its keys under a keychain service, both named `model-discovery` by default. To work with another application's state and keys, name them:

```sh
model-discovery --app my-app --service com.example.my-app check
# or
export MODEL_DISCOVERY_APP=my-app MODEL_DISCOVERY_KEYCHAIN_SERVICE=com.example.my-app
```

`--settings` and `--cache` name the two files directly.

## How it works

- **Endpoints** are OpenAI-compatible: a `base_url` and the name of the API key it needs, if any. A built-in set (Anthropic, OpenAI, Gemini, OpenRouter, a local Ollama) is in `src/builtin.yaml`. The user's changes are kept as an overlay (added or changed endpoints, and the names of removed built-in ones), so a new release of the crate reaches every endpoint the user has not touched, and a removal sticks.
- **The catalog** never blocks: `listing` answers from cache, `refresh` is a `Send` future to run on any task or thread, and two refreshes of one endpoint make one fetch. A `Snapshot` of it is kept between runs, so a run starts with the last lists and refreshes the stale ones (`refresh_stale`) in the background. Each list carries its endpoint and fetch time once. Anthropic's paged `/models` is followed across pages.
- **Health**: each fetch is a check (`Healthy`, `AuthFailed`, `Unreachable`, `Broken`, with its time). A failed fetch keeps the last good list. `Http::ping` asks a model for one token, on demand only.
- **A model the list lacks**: `Listing::vet(model)` gives `Listed`, `NotListed { fetched_at }` (warn, don't fail: the list may be stale) or `Unknown`.
- **Storage**: the `Storage` trait keeps the `Settings` (the registry overlay and recent choices) and the catalog's `Snapshot`. `Files` keeps them in a YAML file for people and a JSON cache that is safe to delete, written atomically; `Files::for_app("my-app")` puts them in the platform's config and cache folders. `Memory` keeps them in memory. Implement `Storage` to keep them anywhere else.
- **Keys** are never written to settings, caches or logs; only their names are. `secret::Keychain` reads a key from a credential `Store`, such as the OS keychain (`secret::os`, service of your choosing, account = the key's name), and then from the environment variable of the same name. `secret::Environment` reads the environment alone.
- **Not here**: generation settings such as temperature and `max_tokens` describe how a caller asks a model, not which model, so they belong in the caller's configuration.

## Features

- `os-keychain` (default): keys in the macOS Keychain, the Windows Credential Manager or the Linux Secret Service, through [`keyring`](https://crates.io/crates/keyring). Without it, keys come from the environment alone.
- `cli`: the `model-discovery` command line program.

## Tests

`cargo test -p model-discovery` is deterministic and offline: the catalog is tested through the `Fetch` trait with a fake fetcher, not a mocked server. Tests against a real endpoint are opt-in:

```sh
# Needs ANTHROPIC_API_KEY in the environment, or in the OS keychain under
# the service MODEL_DISCOVERY_KEYCHAIN_SERVICE names
# (model-discovery when unset).
cargo test -p model-discovery --test live -- --ignored
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
