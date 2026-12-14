# Choosing a model

Free Agent chooses an LLM for an actor with the [`model-discovery`](../model-discovery/README.md) crate, which lives in this repository and is written to be released on its own. It knows nothing of Free Agent; see its README for how it works.

An actor's configuration holds a `ModelSpec`:

```yaml
endpoint:
  base_url: https://api.anthropic.com/v1
  key_name: ANTHROPIC_API_KEY   # the key's name, never the key
model: claude-opus-4-1
```

The core's `models` module is Free Agent's wiring for the crate, which the CLI and the desktop app share:

- **Settings and catalog**: `models::storage()`, files in `<config dir>/free-agent/models.yaml` and `<cache dir>/free-agent/catalog.json`.
- **Keys**: `models::keychain()`, the OS keychain under the service `io.github.wpm.free-agent` (account = the key's name), then the environment variable of the same name.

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

## Live tests with Free Agent's keys

```sh
MODEL_DISCOVERY_KEYCHAIN_SERVICE=io.github.wpm.free-agent \
  cargo test -p model-discovery --test live -- --ignored
```
