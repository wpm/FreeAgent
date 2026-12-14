# Twenty Questions: design

Status: **draft for discussion**. No code yet. Questions for Bill are collected in [Open questions](#open-questions); everything else is a proposal to push on.

## The game

One host and *n* players. The host picks an object. The players work together to find it by asking the host yes/no questions. A guess is a question too ("Is it a teapot?"). If the object is not named within **20 questions**, the host wins.

## What this app is for

The game is easy to write. The point is two prompts that the framework does **not** do for the agents:

1. **Turn-taking.** No turns, no phases, no pacing rules in code. Players must keep from talking over each other because their prompts make them.
2. **Cooperation.** Players discuss what to ask, agree on it, and agree who puts it to the host. The speaker is negotiated, not configured.

Dumber models may fail at both. That is a result, not a bug: the log shows it.

Fixed by Bill (2026-12-14):

| Question | Decision |
|---|---|
| What counts toward 20? | Questions, guesses included |
| Pacing and turn rules | None. Everything is emergent |
| Who hears what | Everybody hears everything. The core framework gains **groups**, with a default broadcast group |
| Designated speaker | Negotiated by the players |
| Message types | None at first, not even "guess". The host decides what counts as a question or a guess |
| Models | Each player and the host get their own model and temperature, with a shared default |
| UI | Straight to the desktop GUI, but it must also run headless with the JSONL log as the only UI |
| Layout | Each game is its own crate, under `apps/` |

## The pieces

```mermaid
flowchart TB
  subgraph core["free-agent (core)"]
    G["groups + broadcast (new)"]
    K["kinds registry: apps add agent kinds (new)"]
    C["Config: defaults + per-agent settings (new)"]
  end
  M["free-agent-models<br/>(ModelSpec, keys, catalog)"]
  L["free-agent-llm (new crate)<br/>LlmAgent: chat client, history,<br/>one call in flight, tools"]
  T["apps/twenty-questions (new crate)<br/>Host, player = plain LlmAgent,<br/>prompts, headless binary"]
  D["desktop + app (GUI)"]
  M --> L
  core --> L
  L --> T
  core --> T
  T --> D
  M --> D
```

Three new things, each its own PR, each a thin vertical:

1. **Groups in the core.** Useful to every game, so it belongs in `free-agent`, not the app.
2. **`free-agent-llm`**: an agent whose behavior is a prompt. Every LLM game needs it, so it is not inside 20 Questions.
3. **`apps/twenty-questions`**: the host, the prompts, example configs, and a headless binary.

Then the GUI learns to run it and to set each agent's model and temperature.

## 1. Groups (core framework)

`ctx.send(to, payload)` already takes a name. `to` may now name a **group** as well as an agent.

- The config may declare groups. Every run also has the group **`everyone`**, holding every agent. (Bill called it "broadcast"; `send("everyone", …)` reads better in code and in the transcript, but the name is cheap to change.)
- A group and an agent may not share a name. Groups are fixed when the run starts (config time, in keeping with "runtime protocol is the last resort").
- A send to a group is **one** `send` event in the log, with `to` = the group, then one `deliver` event per member. Every member gets the same `Message`, so a receiver sees it was said to the group.
- **The sender does not get its own group message.** It is not a thought, and an agent already knows what it said. (It records its own sends in its history.)
- Since everything runs on one thread and each send fills every mailbox at once, all members see group messages in the same order. That is a fact of this implementation, not a promise: agents should behave as if on separate machines and not depend on it.

```yaml
groups:
  players: [alice, bob, carol]   # optional; `everyone` always exists
```

Nothing in 20 Questions needs a group other than `everyone`. The `players` group would let players talk privately, which Bill ruled out for now. It is shown only because the core feature allows it.

## 2. Config: per-agent settings and shared defaults

Today `AgentConfig` is `kind` + `thoughts`, and kinds are a `match` inside the core crate. Apps in their own crates need two changes:

- **Kinds come from outside the core.** `Config::environment` takes a builder: `Fn(&str kind, &AgentSettings) -> anyhow::Result<Box<dyn Agent>>`. `free-agent-llm` provides the `llm` kind; an app crate provides the **tools** that kind can be given (20 Questions: `classify`). The CLI and the desktop app chain the ones they link.
- **Each agent carries open settings** (`#[serde(flatten)]` into a JSON map) that its kind deserializes into its own type. A top-level `defaults:` map is merged under every agent's settings, key by key. That is the "shared default" for model and temperature, and it is generic: the core does not know what a model is.

```yaml
defaults:
  model:
    endpoint: { base_url: https://api.anthropic.com/v1, key_name: ANTHROPIC_API_KEY }
    model: claude-haiku-5-5
  temperature: 0.8

prompts:            # named parts, joined in order to make a system prompt
  rules: |
    You are playing Twenty Questions ...
  team: |
    Talk over a question with the other players before anyone asks it ...
  scout: |
    You like questions that split what is left in half ...

agents:
  host:
    kind: llm
    prompt: [host]
    tools: [classify]       # the game's rules, as code; see section 4
    model: { endpoint: ..., model: claude-opus-5-5 }   # a stronger host
    temperature: 0.2
    secret: a teapot          # absent: the host's model picks one
  alice: { kind: llm, prompt: [rules, team, scout] }
  bob:   { kind: llm, prompt: [rules, team, keeper], temperature: 1.0 }
  carol: { kind: llm, prompt: [rules, team, closer] }
```

Precedence for a model: the agent's own setting, then `defaults:`, then the desktop app's **Default model** (Properties → General). The headless binary has no third level; a missing model is an error naming the agent.

**Prompt parts** come from the October attempt: three players with distinct parts won 4 of 4; four identical players won 0 of 2 because they parroted each other. Negotiating the speaker does not stop us giving players different temperaments.

## 3. `free-agent-llm`: an agent that is a prompt

A **player has no 20 Questions code at all**. It is a generic `LlmAgent` with a prompt. If a player needs Rust to play, the prompt failed, and that is what we want to learn.

### Talking to the model

OpenAI-compatible chat completions, using `ModelSpec` and the keychain from `free-agent-models`. The model acts through **tools**, which are internal to the agent and are *not* message types: what reaches other agents is still a plain string.

| Tool | Effect |
|---|---|
| `say(text)` | `ctx.send("everyone", text)` |
| `wait()` | do nothing; the agent stays silent |
| `wait_for(seconds)` (maybe) | `ctx.think_after(...)`: "if nobody speaks, look again in N seconds" |

Every reply must call one tool (`tool_choice: required`), so "say nothing" is an explicit, logged choice instead of an empty string we have to interpret.

### History

The agent keeps its own transcript (history is agent-owned). Other agents' messages become user turns labelled with the speaker and message id, `[bob, bob/4] Should we ask if it's alive?`; its own `say`s become assistant turns. The system prompt is the joined prompt parts plus the agent's name and the other participants' names.

### One call in flight

LLM calls take seconds, and in a group chat several messages arrive during one. Calling the model once per message would multiply cost by the table size and produce exactly the old burst problem. So the agent **coalesces**:

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Calling: message arrives<br/>(append to history)
  Calling --> Calling: message arrives<br/>(append, mark dirty)
  Calling --> Deciding: model replies
  Deciding --> Calling: dirty and draft is stale<br/>(reconsider: discard draft, call again)
  Deciding --> Idle: act on reply (say / wait)
```

It runs in the handler that found the agent idle; later handlers only append and return. This is ordinary agent state (one `RefCell`), with no framework change.

**Reconsider stale drafts** is the interesting knob. If others spoke while the model was writing, a person would usually look up and rethink before talking. The agent can do the same: throw the draft away (logging it) and call again with the new messages. Bill (2026-12-14): this is cognition inside the player, not a rule. Nobody is ever blocked from speaking, and a model that wants to speak still will. But it is a strong lever on talk-over, so it is a setting (`on_stale: reconsider | send`, default `reconsider`) and both are worth measuring.

### Testing

A `Chat` trait is the seam: a scripted fake for deterministic tests (paused clock, no sleeps, no HTTP mocks), and an opt-in `#[ignore]` live test against Anthropic.

## 4. The host

**Everybody is just a prompt, the host included** (Bill, 2026-12-14). The host is the same `LlmAgent` as a player, with a host prompt. What differs is its **tools**.

A tool is code the app supplies, and an agent's config lists the tools it may call. Players get `say` and `wait`. The host gets `classify`, and **the rules of the game live in that tool's code**: counting, checking the win, blocking leaks, the time limit, ending. So the host's *judgement* is a prompt, and the *rules* are code the host calls, the way a person hosting the game keeps score on paper. Nothing about the host is a special agent kind; `twenty-questions` registers a tool, not an agent.

```yaml
host:
  kind: llm
  prompt: [host]
  tools: [classify]            # from twenty-questions; `say` is not offered
  secret: a teapot
  time_limit: 15m
```

With untyped broadcast, the host must judge from free text **both** whether a message is addressed to it **and** whether it is a question, a guess or chatter. That is where the June attempt failed: it classified a batch by its last line and dropped questions. Bill chose untyped messages on purpose, and agreed that questions and guesses are rules of the game judged by the host. So the host's model **classifies every message**, and the tool's code does the bookkeeping:

```json
{ "classifications": [
    { "message": "bob/7", "addressed_to_host": true, "kind": "question",
      "answer": "no", "text": "No." },
    { "message": "carol/3", "addressed_to_host": false, "kind": "chatter" }
] }
```

`classify` is the host's only way to speak. Its code:

- **Checks every message got a classification.** Each names a message id; a message the host skipped goes back into its next call, logged as `unclassified`. This is the June bug made impossible to miss silently.
- **Counts.** Numbers questions and guesses (a guess is a question), ignores a second classification of the same message, and writes the announcement: `Question 7: No. (13 left)`. Players learn the count from what the host says.
- **Checks a win.** The model says a guess is correct; code accepts it only if the guess text names the object, normalized for case, articles and plurals. Otherwise it is logged as `disputed` and counts as a wrong guess.
- **Blocks leaks.** A host `text` containing the object's name, or its head noun, is cut back to the bare "Yes"/"No".
- **Ends the game.** A correct guess, the 20th question answered, or `time_limit` passing (a `think_after` timer set at the start) makes code send the final line, revealing the object on a loss, and call `ctx.stop()`.
- **Logs.** Each classification is a `log` event, so a transcript shows what the host thought every message was. The GUI's question counter reads these.

One `classify` tool rather than several (`answer_question`, `judge_guess`) is deliberate: a classification of *every* message, chatter included, is what lets code see a dropped question. If small hosts cannot fill in the schema, separate tools are the fallback, at the cost of that visibility.

**The judge's context.** October's host was most accurate shown the question *alone*, rewritten about the object ("Is a teapot alive?"). Our host needs the conversation to tell who is addressing it, so the first cut gives it the history. Splitting classify-with-history from answer-without is a later experiment the logs can score.

### The secret

From config (`secret: a teapot`) for repeatable runs and evals. Absent, the host's model picks one at the start (October used temperature 1.2 and a random narrow category). Either way it is logged at the start, since the log is training data.

## A game, end to end

```mermaid
sequenceDiagram
  participant H as host
  participant A as alice
  participant B as bob
  participant C as carol
  Note over H: inception: "start"
  H->>A: (everyone) I'm thinking of an object. 20 questions.
  Note over A,C: each player calls its model once
  A->>B: (everyone) Let's start broad: alive or not?
  B->>A: (everyone) Agreed. Alice, you ask.
  Note over C: carol's draft "I'll ask!" is stale: reconsider, then wait()
  A->>H: (everyone) Host: is it alive?
  Note over H: classify: bob/1 chatter, alice/2 question → code counts 1
  H->>A: (everyone) Question 1: No. (19 left)
  Note over A,C: discussion continues ...
  C->>H: (everyone) Host: is it a teapot?
  Note over H: classify: guess, correct, names the object → code ends the game
  H->>A: (everyone) Yes! It was a teapot. You got it in 9.
  Note over H: ctx.stop()
```

(Every arrow is a send to `everyone`; each lands with all other agents. The diagram draws one arrow to keep it legible.)

## Running it

- **Headless:** `cargo run -p twenty-questions -- game.yaml --log game.jsonl`. The log is the only output; `--log -` writes it to standard output. Ctrl-C stops the run cleanly.
- **GUI:** the desktop app links `twenty-questions` and opens the same YAML. Layout (Bill, 2026-12-14):
  - **Colors by role:** every player is one color, the host another. Since players share a color, each balloon shows the speaker's name.
  - **Sides:** the host is always on the right. Players are spread evenly over left and right (alternating in name order), so with three players two are on the left and one sits on the right under the host's side, told apart by color.
  - **Game-state balloons:** a centered balloon in a neutral color marks each change in the game: a question used (`Question 7: No. 13 left`), a guess made, the game won, lost or out of time. These come from the `classify` tool's log events, not from parsing the host's text.
  - **Properties → Configuration** gains a model picker (from `free-agent-models`) and a temperature field per agent, plus the shared default. Edits apply to the next run; a **Save** writes them back to the YAML.

  To keep the GUI free of 20 Questions code, the layout is generic: an agent's config may carry `display: { color: host, side: right }` (agents with the same `color` key share a color; `side` absent means "spread evenly"), and a `log` event whose data has an `announce` field is drawn as a centered balloon. The 20 Questions example config sets `display` on each agent; `classify` writes `announce`.

## Measuring the prompts

Since the prompts are the product, the log should score them. A small `twenty-questions score game.jsonl` (later) reports:

- won or lost, and in how many questions;
- **talk-over**: messages sent while the sender's own call had unseen messages (needs `on_stale: send` to be interesting), and two questions to the host within N seconds of each other;
- **unagreed questions**: questions to the host by someone other than the last speaker named in discussion (approximate; the host can classify that too, if we like);
- wasted questions: repeats, and questions answered by earlier answers;
- the host's classifications that a human later marks wrong, which is the eval set October found most useful.

## Plan: thin verticals

1. **Groups** in the core, with `everyone`; arithmetic still passes. Kinds registry and open per-agent settings with `defaults:`.
2. **`free-agent-llm`**: `LlmAgent` with a fake `Chat`, coalescing, `say`/`wait`; one live test.
3. **`apps/twenty-questions`, headless**: host with `classify`, code counting, win check, leak block, time limit, **one** player, fixed secret.
4. **n players** and the prompts. This is where the real work starts: iterate on prompts against logs.
5. **GUI**: run it in the desktop app, question counter, per-agent model and temperature.
6. **Score** command.

## Decided (Bill, 2026-12-14)

- One tool, named `classify`, judging every message.
- Everybody is just a prompt; the game's rules are the code of the tools the host calls.
- Stale drafts are reconsidered inside the player, as cognition.
- Code checks the win and blocks leaks.
- The host has a time limit.

## Open questions

1. **Group name:** `everyone` or `broadcast`?
2. **Cost.** Every player calls its model on every message, so a 4-player game of ~150 messages is roughly 300 to 600 calls even with coalescing. Fine for Haiku-class players; worth knowing before trying Opus at every seat.
3. **`wait_for` for players?** A player that says nothing can only be woken by someone else. A `wait_for(seconds)` tool lets it look again after a quiet spell. Proposed yes; the time limit already stops a dead game.
