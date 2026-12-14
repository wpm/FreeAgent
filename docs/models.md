# Choosing a model

Free Agent chooses an LLM for an actor with the [`model-discovery`](../model-discovery/README.md) crate, which lives in this repository and is written to be released on its own. It knows nothing of Free Agent; see its README for how it works.

An actor's configuration holds a `ModelSpec`:

```yaml
endpoint:
  base_url: https://api.anthropic.com/v1
  key_name: ANTHROPIC_API_KEY   # the key's name, never the key
model: claude-opus-4-1
```

The core's `models` module is Free Agent's wiring for the crate, which the desktop app (and, with the names below, the crate's CLI) uses:

- **Settings and catalog**: `models::storage()`, files in `<config dir>/free-agent/models.yaml` and `<cache dir>/free-agent/catalog.json`.
- **Keys**: `models::keychain()`, the OS keychain under the service `io.github.wpm.free-agent` (account = the key's name), then the environment variable of the same name.

## Try it

The crate's command line program works on Free Agent's settings, catalog and keys when told their names:

```sh
export MODEL_DISCOVERY_APP=free-agent MODEL_DISCOVERY_KEYCHAIN_SERVICE=io.github.wpm.free-agent
cargo run -p model-discovery --features cli -- check
cargo run -p model-discovery --features cli -- select anthropic claude-opus-4-1   # prints the ModelSpec
```

See the crate's README for every command.

## Live tests with Free Agent's keys

```sh
MODEL_DISCOVERY_KEYCHAIN_SERVICE=io.github.wpm.free-agent \
  cargo test -p model-discovery --test live -- --ignored
```
