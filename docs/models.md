# Choosing a model

The `free-agent` library's `models` module chooses an LLM for an actor, with no UI: the part a model picker (a panel with a **Base URL** dropdown, a **Model** dropdown and a details box) stands on.

An actor's configuration holds a `ModelSpec`:

```yaml
endpoint:
  base_url: https://api.anthropic.com/v1
  key_name: ANTHROPIC_API_KEY   # the key's name, never the key
model: claude-opus-4-1
```

Every endpoint is OpenAI-compatible. Keys live in the OS keychain (service `io.github.wpm.free-agent`, account = the key's name) or in the environment variable of the same name, as in the earlier Free Agent.

| Panel part | Comes from |
|---|---|
| Base URL dropdown | `Registry::entries()`, by name, with `Origin` and the endpoint's `Listing::health()` (`has_gone_down()` = the red X) |
| Model dropdown | `Catalog::listing(&endpoint).models`, at once, from cache; `Catalog::watch` says when a fresh list arrives |
| Details box | `ModelInfo::details()`: whatever the provider says beyond the id, as YAML |
| Starting choice | `Recent::last()` |

```mermaid
flowchart LR
  B["builtin.yaml (in source)"] --> R["Registry"]
  O["user overlay: added / removed"] --> R
  R -- endpoints --> C["Catalog (shared, Send + Sync)"]
  C -- "GET {base_url}/models (background)" --> E[("endpoint")]
  C -- "listing now, watch for fresh" --> P["picker"]
  P -- ModelSpec --> A["actor config"]
  P -- remember --> Re["Recent"]
  O & Re --> S[("models.yaml")]
  C --> K[("catalog.json")]
```

- **Built-in endpoints** are in `core/src/models/builtin.yaml`. The user's changes are saved as an overlay (added or changed endpoints, and the names of removed built-in ones), so an upgrade reaches every endpoint the user has not touched, and a removal sticks.
- **The catalog** never blocks: `listing` answers from cache, `refresh` is a `Send` future to run on any task or thread, and two refreshes of one endpoint make one fetch. It is saved to disk, so a run starts with the last lists and refreshes the stale ones (`refresh_stale`) in the background. Each list carries its endpoint and fetch time once.
- **A model the list lacks**: `Listing::vet(model)` gives `Listed`, `NotListed { fetched_at }` (warn, don't fail: the list may be stale) or `Unknown`.
- **Where state lives**: `paths::settings()` (`<config dir>/free-agent/models.yaml`) and `paths::catalog()` (`<cache dir>/free-agent/catalog.json`), the same for the CLI and the desktop app.
- **Not here**: generation settings such as temperature and `max_tokens` belong in the actor's configuration, not in `ModelSpec`.
- **Health**: each fetch is a check (`Healthy`, `AuthFailed`, `Unreachable`, `Broken`, with its time). A failed fetch keeps the last good list. `Http::ping` asks a model for one token, on demand only.

## Try it

```sh
cargo run -p free-agent --bin free-agent-models -- endpoints
cargo run -p free-agent --bin free-agent-models -- key set ANTHROPIC_API_KEY   # paste the key
cargo run -p free-agent --bin free-agent-models -- check                       # every endpoint at once
cargo run -p free-agent --bin free-agent-models -- models anthropic --details
cargo run -p free-agent --bin free-agent-models -- select anthropic claude-opus-4-1   # prints the ModelSpec
cargo run -p free-agent --bin free-agent-models -- ping anthropic claude-opus-4-1     # costs one token
cargo run -p free-agent --bin free-agent-models -- add local http://localhost:8080/v1
cargo run -p free-agent --bin free-agent-models -- remove openai
cargo run -p free-agent --bin free-agent-models -- recent
```

## Tests

`cargo test -p free-agent --test models` (and the module's unit tests) is deterministic and offline: the catalog is tested with a fake `Fetch`, our own seam, not a mocked server. Tests against a real endpoint are opt-in:

```sh
cargo test -p free-agent --test models_live -- --ignored   # needs ANTHROPIC_API_KEY
```
