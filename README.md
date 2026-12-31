# Free Agent

Self-directed actors that talk by sending asynchronous messages.

This is a ground-up rewrite. The previous code (the actor library and the Social Deduction app) is at the tag [`social-deduction-v0.2.1`](https://github.com/wpm/FreeAgent/tree/social-deduction-v0.2.1).

## Layout

```mermaid
flowchart TB
  subgraph adder["apps/adder: free-agent-adder"]
    AL["lib: its kinds of actor"]
    CLI["bin adder (CLI)"]
  end
  subgraph twenty["apps/twenty-questions: free-agent-twenty-questions"]
    TL["lib: the llm kind with the classify tool"]
    TCLI["bin twenty-questions (CLI)"]
  end
  subgraph werewolf["apps/werewolf: free-agent-werewolf"]
    WL["lib: the werewolf kind, the game's environment"]
    WCLI["bin werewolf (CLI)"]
  end
  GUI["gui: free-agent-gui (Tauri back end)"]
  UI["gui/ui: free-agent-gui-ui (Leptos, wasm32)"]
  CORE["core: free-agent (actors, episode, log)"]
  TYPES["types: free-agent-types (Message, Event, Config)"]
  MD["model-discovery (endpoints, model catalog, keys)"]
  CLI --> AL --> CORE --> TYPES
  TCLI --> TL --> CORE
  WCLI --> WL --> CORE
  CORE --> MD
  GUI --> AL
  GUI --> TL
  GUI --> WL
  GUI --> CORE
  UI --> TYPES
  GUI -. hosts .-> UI
```

- **`core/`** is the library, `free-agent`: actors, the episode that runs them, and the JSONL log. Its `llm` module is an actor that is a prompt and acts through tools. Its `social` module has the discussions and votes that social games are made of. Its `models` module holds Free Agent's settings for `model-discovery`.
- **`model-discovery/`** finds the models OpenAI-compatible endpoints offer and remembers the user's choice. It knows nothing of Free Agent and is meant to be released on its own.
- **`types/`** is `free-agent-types`, the data the core shares with the front end. It builds for wasm32; the core is native only and re-exports it.
- **`apps/<app>/`** is one app, its own crate: its kinds of actor (`KINDS` and `build`) and its own CLI. Its configuration files live beside it. Apps share no CLI code yet; that may be factored out once there are more of them.
- **`gui/`** is `free-agent-gui`, the one desktop app (Tauri), which loads and runs any app's configuration. It depends on every app crate and builds a configuration's actors from whichever app has the kind. The `llm` kind is every app's, and has all their tools. A game with roles checks them when its configuration is loaded, and deals them when it is run. **`gui/ui/`** is its Leptos front end, depending only on `types` and [leptos-rich-chat](https://crates.io/crates/leptos-rich-chat).

## Try it

```sh
cargo run -p free-agent-adder -- run apps/adder/adder.yaml
```

The actor `asker` starts with one thought: ask `adder` for the sum of `[2, 3]`. It sends `[2, 3]`, `adder` answers `5`, and `asker` stops the run. The JSONL log goes to standard output, or to a file with `--log run.jsonl`.

### Twenty Questions

A host has an object in mind, and the players work together to find it. They have twenty yes-or-no questions, guesses included, and a time limit (15 minutes unless the host's `time_limit` says otherwise). If nobody names the object by then, the host wins.

```sh
cargo run -p free-agent-twenty-questions -- apps/twenty-questions/three-players.yaml --log game.jsonl
cargo run -p free-agent-twenty-questions -- score game.jsonl
```

It needs an Anthropic API key, `ANTHROPIC_API_KEY`, in the keychain or the environment. `one-player.yaml` is a game with a single player. The log is the only output; `score` sums up a game from it.

Everybody is the same `llm` kind of actor, with different prompts and tools. There are no turns or pacing rules in code: taking turns and cooperating is the job of the players' prompts. The rules of the game are the code of the host's one tool, `classify`:

- The host's model says what each message is (a question or guess put to the host, or chatter) and answers it. The code counts the questions and says the answers.
- A plain guess of the object's name put to the host ("Host: is it a teapot?") wins, whatever the host's model answers. A guess the model calls right does not win unless it holds the name.
- A reply that gives the name away is cut to "Yes." or "No."
- A guess put before time runs out still counts if the host is only then judging it. The game waits up to 30 seconds for that.

The host's `secret` setting names the object; without it, the host's model picks one.

### Werewolf

A few werewolves hide among villagers. By night the werewolves choose a player to kill, a doctor protects a player, and a seer learns whether a player is a werewolf. By day everyone alive talks and votes on whom to banish. The villagers win once the last werewolf is dead, and the werewolves once they are as many as everyone else.

```sh
cargo run -p free-agent-werewolf -- apps/werewolf/seven-players.yaml --log game.jsonl
```

`seven-players.yaml` has seven players on one model and needs an Anthropic API key, as Twenty Questions does. In `two-models.yaml` the werewolves have another model than the villagers, and each a prompt of its own. `random.yaml` is a game whose players have no model and vote at random, so it needs no key.

The game is run by its environment, an actor that is code and has no model. Every word and every vote goes through it, and it passes each on to the players who may know of it. Talk and voting are open together from the start of each day and night. A vote closes once a majority has stood for 20 seconds, and voters may change their minds until then. The environment's `night`, `day` and `settle` settings change how long things take. Who has which role is dealt at random for every episode, and the log records the deal. A role's `display` gives its players' color on the desktop; no player is told of it.

### On the desktop

The desktop app is a [Tauri](https://tauri.app) window holding a [Leptos](https://leptos.dev) chatroom, drawn with [leptos-rich-chat](https://crates.io/crates/leptos-rich-chat), that shows what the actors say to each other. In a game such as Werewolf, whose players talk and vote through its environment, each line and vote is shown once, in the player's own name. The environment's own words are in the middle, and what only some players can see is marked with who they are.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked trunk --version 0.22.3   # the version CI builds with
cargo install --locked tauri-cli --version "^2"   # --locked: unpinned deps break the build
cd gui
cargo tauri dev
cargo tauri build   # a packaged app, in target/release/bundle
```

On Linux, Tauri needs WebKitGTK and friends first: see [Tauri's prerequisites](https://tauri.app/start/prerequisites/).

The app starts with one of the default configurations: the YAML files in the apps' folders, built into the program, so nothing in the app can change them. **New** in the File menu has them all. **Load** opens a configuration of your own (or any app's, such as the YAML file above) or the log of a past run. A log shows its whole transcript at once, and its configuration becomes the loaded one, so **Run** plays the same setup again. A path given to the app as its one argument is loaded at once. A run on screen keeps the colors and sides of its own configuration, whatever is loaded since. The configuration, with any unsaved edits, and the run on screen come back when the app is opened again. Quitting during a run stops it first. The window's title is the configuration's name, marked "Edited" while it has unsaved edits, and before another one replaces it the app asks whether to save it. The toolbar says where the run on screen is, with the time left if that is limited: `Turn 2 · Night · 1:34 left` in Werewolf, `3 of 20 questions used · 12:05 left` in Twenty Questions, and `Running` for actors that do not say. A run that is over says `Ended` in place of the time. The game's own words come from the `status` it logs: `{ text, ends_in_ms }` in a `log` event's data. The bar at the bottom has the path of the run's log, with a button that copies it. The toolbar's buttons are Load (a folder), Run (a triangle, or a square to stop a run) and Settings (a gear). Load and Run are in the File menu too, as Cmd+O and Cmd+R (Ctrl elsewhere than macOS), with Save (Cmd+S) and Save As (Cmd+Shift+S). Run stays disabled until a configuration is loaded, and Load is disabled during a run. The actors run natively, on a thread of their own, exactly as in the CLI, and each episode writes its JSONL log to `Documents/Free Agent/Runs` (the transcript ends with its path). Colors come from a fixed palette (primary colors first), so a configuration looks the same every run. An actor's optional `display: { color, side }` setting decides its look: a `color` that names a palette color (`red`, `blue`, `yellow`, `green`, `orange`, `purple`, `teal`, `pink`, `brown`, `slate`) is that actor's, any other `color` key is shared by the actors that give it, an actor with none has its own, and `side` (`left` or `right`) puts its balloons there. Actors without a `side` alternate left and right in name order. Over every balloon is the speaker's name, with the role it was dealt if any, and whom it speaks to unless that is everyone: `Alice (werewolf) to Bob (werewolf)`. What the game tells some players is `Game to Carol (seer)`, and a choice only the game sees is `Carol (seer) to Game`. A `log` event whose data has an `announce` string, a change in a game, a setting that a model refused or a reply that a content filter blocked, is a centered balloon in a neutral color; only these, what a game's environment says and the app's own notices are centered.

The Settings button, or **Settings…** in the menu (Cmd+, on macOS, Ctrl+, elsewhere), opens the settings. **General** holds the **Default model**, chosen from model discovery's endpoints and their models and kept as its most recent choice in Free Agent's `models.yaml`, and takes the API key for that model's endpoint, which goes straight to the system's keychain. An actor uses the model in its settings, then the one in `defaults:`, then the default model, which the run's log records in its configuration's `defaults:`. Once a configuration is loaded, there are two more tabs. The first has the configuration's name, and holds a model picker and a temperature field for `defaults:`, for the players and each of their roles, with how many there are, and for each actor, in the file's order. **Prompts** has every prompt in `prompts:`, by name, in full, with who uses it, to read and edit. The game's rules are not among them. Some models refuse a temperature; the actor then runs without one, and the transcript and the log say so. **Apply** puts the edits of all the tabs to use, from the next run on, and is enabled while there are any; a dot marks the tabs that have them. **Cancel** drops them and closes the window, but asks first if they include prompt text. **Save** writes the applied configuration back to its file (its comments are lost), and **Save As** to a new one, which it is then named after. A default configuration, and one from a run's log, has no file, so Save asks for a new one too. **Restore defaults** fills all the tabs with the default configuration that this one is based on, to apply or cancel like any other edit. Model lists come from the cached catalog at once, and stale ones are fetched in the background.

Everything in the window can be done from the keyboard: Tab and Shift+Tab go through the buttons, fields and transcript, the arrow keys go from one settings tab to the next, Cmd+Return (Ctrl+Enter) applies and Escape cancels.

```mermaid
flowchart LR
  subgraph window["webview: ui (Leptos, wasm32)"]
    UI["chatroom"]
  end
  subgraph native["gui (Tauri, native)"]
    C["commands: open, open_default, set_config, save_config, run, stop, set_title, models"]
    T["episode thread: Episode"]
  end
  UI -- invoke --> C
  C -- start / stop --> T
  T -- "episode-event, episode-finished" --> UI
  T --> LOG[("JSONL log")]
```

A released app looks for a newer release when it starts, and offers to install it. On Linux only the AppImage does; a `.deb` or `.rpm` is updated by its package manager. An app built from this repository never looks.

### Choosing a model

The `model-discovery` crate is the part of a model picker below the UI: OpenAI-compatible endpoints (a built-in set plus your own), each one's model list (cached, refreshed in the background, with health), and remembered choices. See [docs/models.md](docs/models.md).

```sh
MODEL_DISCOVERY_APP=free-agent MODEL_DISCOVERY_KEYCHAIN_SERVICE=io.github.wpm.free-agent \
  cargo run -p model-discovery --features cli -- check
```

### Keychain prompts on macOS

API keys live in the macOS Keychain, under the service `io.github.wpm.free-agent`. A run reads each key at most once. The Keychain trusts an app by its code signature, but every cargo build gets a new ad-hoc signature, so "Always Allow" would last only until the next rebuild. Run this once per Mac:

```sh
scripts/macos/dev-signing-setup.sh
```

It makes a self-signed "Free Agent Dev" code-signing certificate. From then on `cargo run`, `cargo test` and `cargo tauri dev` sign each binary with it before running it (the runner in `.cargo/config.toml`), all under one identifier. One "Always Allow" then covers every Free Agent binary across rebuilds.

## Model

An **episode** is one run of many **actors**. A referee, when a game needs one, is just an actor.

- **One kind of message**: `{id, from, to, payload}`, where the payload is any JSON value. An actor may deserialize it into its own types. The id is the sender's name and its own count (`asker/2`).
- **Thoughts are messages to yourself.** Each actor has one queue, holding received messages and thoughts together in the order they were sent; each message still says which it is (`from == to` is a thought). `ctx.think(p)` is `ctx.send(own_name, p)`. Acting on its own initiative is just handling thoughts.
- **Inception.** The configuration can give an actor initial thoughts. The program adds every actor, then awaits `start`, which puts those thoughts on the actors' queues and runs until the run stops. There is no ready barrier: queues buffer.
- **One loop, one thread.** The episode takes from every actor's queue, and starts a handler call for each message as it arrives, so many calls are in flight at once, several per actor if need be. They are concurrent, not parallel: all of them run inside one future on one thread, which is the simplest design and needs no `Arc` or locks. Revisit it if actors start blocking each other. The episode does not coordinate an actor's thoughts with its input; if a message can go stale, the actor decides.
- **Timers are delayed thoughts.** `ctx.think_after(delay, p)` puts `p` on the actor's own queue as a thought once `delay` has passed. The central loop keeps every timer in one `tokio_util` `DelayQueue`; a due timer becomes an ordinary thought, sent and logged like any other. Queues never back up (each message gets a handler call as soon as it arrives), so timers need no priority. A timer cannot be cancelled: an actor ignores one it no longer wants, e.g. by a number in its payload. Stop drops timers not yet due.
- **Context.** A handler gets `send` (its only act in the world), `think` and `think_after`, `log` (an annotation for the run log, seen by no actor) and `stop`. Actors cannot start a run.
- **Stop** acts at once: running handlers are cancelled, undelivered messages are dropped, the log is flushed, and the run ends. A run ends only by a stop: from an actor, from outside (Ctrl-C), or because a handler failed.
- **Actors own their state.** Actors share nothing and know each other only by name, as if on separate machines. Handlers take `&self`. By convention, an actor with mutable state keeps it all in one field of its own struct, such as `state: RefCell<S>`. History, if an actor wants one, is part of that state.

```mermaid
flowchart LR
  subgraph episode["episode"]
    L["central loop"]
  end
  AQ[("asker's queue")]
  DQ[("adder's queue")]
  AQ & DQ --> L
  TQ[("timers")]
  L -- "handle(message)" --> H["handlers in flight"]
  H -- "send, think" --> AQ & DQ
  H -- think_after --> TQ
  TQ -- "when due" --> AQ & DQ
  H -- "send, deliver, timer, log, stop" --> LOG[("JSONL log")]
```

## Configuration

```yaml
actors:
  asker:
    kind: asker              # a kind of actor the app writes in Rust
    thoughts:                # inception: its first thoughts
      - { to: adder, numbers: [2, 3] }
  adder:
    kind: adder
```

`defaults:` holds settings every actor shares, and `prompts:` holds named text that `llm` actors build their prompts from. `game_rules:` holds text like it that is part of the game rather than of how somebody plays it, which the desktop app neither shows nor lets anyone change. `name:` is what the app calls the configuration. [three-players.yaml](apps/twenty-questions/three-players.yaml) uses them all.

Only the default configurations have `game_rules:`. A file the app saves says `based_on: twenty-questions/three-players` instead, and gets the rules of that default whenever it is loaded, in the app or on the command line. It cannot have rules of its own beside them. A run's log has the whole configuration, so running it again uses what it was played with: the rules, and a value for every setting the file left out, such as `max_tokens`. A setting that is still absent there was not used: no temperature was sent to the model, or a night had no time limit. A `seed` left out stays out too, so that running the log again plays a new game.

A game can give its number of players instead of naming each one, and say how each role is set up. Who has which role is dealt at random for every episode, and the configuration has no way to say it:

```yaml
players:
  count: 7
  kind: llm                  # settings every player shares, over defaults:
  tools: [speak, vote]
  roles:                     # settings each role adds, over those
    werewolf:                # a list, so that its players differ
      - { count: 1, prompt: [rules, werewolf, bold] }
      - { count: 1, prompt: [rules, werewolf, quiet] }
    seer: { count: 1, prompt: [rules, seer] }
    villager: { prompt: [rules, villager] }   # no count: the rest
actors:
  environment: { kind: werewolf }
```

The players are named Alice, Bob, Carol and so on. Which roles there are is the game's to say, as a Rust enum (see the `players` module), so a file that names another is an error.

## Log

One JSON object per line, each with `time`, `run` (a UUID per run) and `event`:

| event | fields |
|---|---|
| `start` | `config`: the configuration, complete enough to run the same setup again; `deal`: each player's `name`, `role` and which `block` of the role's settings it has, if there are `players:` |
| `send` | `message`, `recipients` |
| `timer` | `actor`, `delay_ms`, `payload` |
| `deliver` | `actor`, `id` |
| `log` | `actor`, `data` |
| `error` | `actor`, `id`, `error` |
| `stop` | `by` (absent when stopped from outside) |

Each call of an `llm` actor's model is a `log` event whose data is `{"model_call": …}`: what was added to the actor's transcript since its last call (by message and tool-call id), the system prompt if it changed, the tools on offer, the settings used, the reply, whether it was acted on, thrown away or blocked by the endpoint's content filter, how long the call took, and the endpoint's answer as it was received. Together with the messages and tool results in the log, that is enough to rebuild every request exactly. The `llm` module's `ModelCall` documents it.

## Releases

[RELEASING.md](RELEASING.md) says how the desktop app and the crates are released.

## License

MIT or Apache-2.0, at your option.

## Conventions

Documentation standards (enforced by lints and CI) and how times and durations are written are in [docs/conventions.md](docs/conventions.md).
