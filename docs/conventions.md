# Conventions

## Documentation

Every crate follows the RustDoc conventions, and the workspace's lints (in the root `Cargo.toml`) enforce them:

- Every crate and module starts with `//!` docs saying what it is for.
- Every public item has a doc comment whose first line is a one-sentence summary (`missing_docs`).
- A public function that returns `Result` says when it fails in an `# Errors` section (`clippy::missing_errors_doc`); one that can panic says when in a `# Panics` section (`clippy::missing_panics_doc`).
- Code, identifiers and file names are in backticks (`clippy::doc_markdown`; extra product names are allowed in `clippy.toml`).
- Links to other items are intra-doc links (`` [`Catalog`] ``), and examples are doctests that compile, so they cannot go stale.

CI runs `cargo clippy -D warnings` and `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`, so a missing doc or a broken link fails the build.

## Times and durations

- **Anything a person reads or edits**, such as YAML configuration, settings files and caches: durations and times go through [`humantime-serde`](https://crates.io/crates/humantime-serde), so a duration reads `5m` rather than `300` and a time is RFC 3339.
- **The JSONL logs**, which are data for training and analysis: durations are plain numbers with the unit in the field name (`delay_ms`, `latency_ms`), so they aggregate easily. Timestamps are RFC 3339.
