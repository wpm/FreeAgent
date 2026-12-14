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

## Example

```rust,no_run
use model_discovery::{Catalog, Files, Health, Http, ModelDiscovery, secret};

# async fn example() -> anyhow::Result<()> {
// Keys from the OS keychain under this app's name, then the environment.
let keys = secret::os::keychain("com.example.my-app");
let catalog = Catalog::new(Http::new(keys), Catalog::DEFAULT_TTL);
let discovery = ModelDiscovery::open(Files::for_app("my-app").unwrap(), catalog)?;

let anthropic = discovery.endpoint("anthropic").unwrap();
let listing = discovery.catalog().refresh(anthropic).await;
if listing.health() == Health::Healthy {
    for model in listing.models.iter() {
        println!("{:40} {}", model.id, model.display_name());
    }
}
discovery.save_catalog()?;
# Ok(())
# }
```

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

## Tests

`cargo test -p model-discovery` is deterministic and offline: the catalog is tested through the `Fetch` trait with a fake fetcher, not a mocked server. Tests against a real endpoint are opt-in:

```sh
# Needs ANTHROPIC_API_KEY in the environment, or in the OS keychain under
# the service MODEL_DISCOVERY_KEYCHAIN_SERVICE names.
cargo test -p model-discovery --test live -- --ignored
```

## License

MIT or Apache-2.0, at your option.
