# Changelog

All notable changes to `model-discovery` are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [0.1.0]

The first release.

### Added

- Endpoint `Registry` with a built-in set and a user overlay.
- Headers an API needs on every request, such as Anthropic's `anthropic-version`, kept by base URL in `required_headers.yaml` and sent with every request.
- `Catalog` of each endpoint's models: cached, shared, refreshed in the background, with `Health`.
- `Recent` choices and `Settings`.
- `Storage` trait with `Files` and `Memory` backends; `ModelDiscovery` front door.
- API keys through `secret::Keychain`: the OS keychain (`os-keychain` feature), then the environment.
- The `model-discovery` command line program (`cli` feature).
