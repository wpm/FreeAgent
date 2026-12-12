# Free Agent

Self-directed agents that talk by sending asynchronous messages.

This is a ground-up rewrite. The previous code (the actor library and the Social Deduction app) is in the git history before this commit.

## Try it

```sh
cargo run -- run examples/arithmetic.yaml
```

The agent `asker` starts with one thought: ask `adder` for the sum of `[2, 3]`. It sends `[2, 3]`, `adder` answers `5`, and `asker` stops the run. The JSONL log goes to standard output, or to a file with `--log run.jsonl`.

### On the desktop

The desktop app is a [Tauri](https://tauri.app) window holding a [Leptos](https://leptos.dev) chatroom, drawn with [leptos-rich-chat](https://crates.io/crates/leptos-rich-chat), that shows every message the agents send, as `Message`'s `Display` writes it.

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk tauri-cli
cd desktop
cargo tauri dev
cargo tauri build   # a packaged app, in target/release/bundle
```

On Linux, Tauri needs WebKitGTK and friends first: see [Tauri's prerequisites](https://tauri.app/start/prerequisites/).

Load a configuration (the same YAML file as above), or pass its path to the app as its one argument, then press **Run**. Run stays disabled until a configuration is loaded. The agents run natively, on a thread of their own, exactly as in the CLI, and each episode writes its JSONL log to the app's log folder (the transcript ends with its path). Each agent gets its own color from a fixed palette (primary colors first) and the agents alternate between the left and right sides, so a configuration looks the same every run. The ⚙ button, or **Settings…** in the menu (Cmd+, on macOS, Ctrl+, elsewhere), opens the properties: a **General** tab (a default model name, not used yet) and, once a configuration is loaded, a **Configuration** tab showing its agents.

```mermaid
flowchart LR
  subgraph window["webview: app (Leptos, wasm32)"]
    UI["chatroom"]
  end
  subgraph native["desktop (Tauri, native)"]
    C["commands: open_config, run, stop"]
    T["episode thread: Environment"]
  end
  UI -- invoke --> C
  C -- start / stop --> T
  T -- "episode-event, episode-finished" --> UI
  T --> LOG[("JSONL log")]
```

## Model

A run has one **environment** and many **agents**. A referee, when a game needs one, is just an agent.

- **One kind of message**: `{id, from, to, payload}`, where the payload is any JSON value. An agent may deserialize it into its own types. The id is the sender's name and its own count (`asker/2`).
- **Thoughts are messages to yourself.** Each agent has a received queue and a thought queue; `ctx.think(p)` is `ctx.send(own_name, p)`. Acting on its own initiative is just handling thoughts.
- **Inception.** The configuration can give an agent initial thoughts. The program adds every agent, then awaits `start`, which puts those thoughts on the queues and runs until the run stops. There is no ready barrier: queues buffer.
- **One loop, one thread.** The environment treats every agent's received and thought queues alike, and starts a handler call for each message as it arrives, so many calls are in flight at once, several per agent if need be. They are concurrent, not parallel: all of them run inside one future on one thread, which is the simplest design and needs no `Arc` or locks. Revisit it if agents start blocking each other. The environment does not coordinate an agent's thoughts with its input; if a message can go stale, the agent decides.
- **Context.** A handler gets `send` (its only act in the world), `log` (an annotation for the run log, seen by no agent) and `stop`. Agents cannot start a run.
- **Stop** acts at once: running handlers are cancelled, undelivered messages are dropped, the log is flushed, and the run ends. A run ends only by a stop: from an agent, from outside (Ctrl-C), or because a handler failed.
- **Agents own their state.** Agents share nothing and know each other only by name, as if on separate machines. Handlers take `&self`. By convention, an agent with mutable state keeps it all in one field of its own struct, such as `state: RefCell<S>`. History, if an agent wants one, is part of that state.

```mermaid
flowchart LR
  subgraph env["environment"]
    L["central loop"]
  end
  subgraph asker
    AR[("received")]
    AT[("thoughts")]
  end
  subgraph adder
    DR[("received")]
    DT[("thoughts")]
  end
  AR & AT & DR & DT --> L
  L -- "handle(message)" --> H["handlers in flight"]
  H -- send --> AR & DR
  H -- think --> AT & DT
  H -- "send, deliver, log, stop" --> LOG[("JSONL log")]
```

## Configuration

```yaml
agents:
  asker:
    kind: asker              # a kind of agent written in Rust
    thoughts:                # inception: its first thoughts
      - { to: adder, numbers: [2, 3] }
  adder:
    kind: adder
```

## Log

One JSON object per line, each with `time`, `run` (a UUID per run) and `event`:

| event | fields |
|---|---|
| `start` | |
| `send` | `message` |
| `deliver` | `agent`, `id` |
| `log` | `agent`, `data` |
| `error` | `agent`, `id`, `error` |
| `stop` | `by` (absent when stopped from outside) |

## License

MIT or Apache-2.0, at your option.
