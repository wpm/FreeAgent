# free-agent-types

The data that the parts of [Free Agent](https://crates.io/crates/free-agent) share: the messages its actors send, the events a run logs, and a run's configuration.

It is plain data with serde and nothing native, so a program that only reads or shows runs, such as a front end compiled to WebAssembly, can use it without the library that runs them. `free-agent` re-exports the types here that its users need, so a program that runs actors depends on that crate alone.

The two crates are released together, with the same version.

## License

MIT or Apache-2.0, at your option.
