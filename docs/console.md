# Test console

`personoid serve` ships a dependency-free web console in `demo/web/`. It is
the primary place to test the runtime: it shows what the runtime knows, not
just what it says. Demos live under `demo/` (see `demo/README.md`); the server
and API live in `crates/personoid-serve`.

## Why not an existing chat app

We evaluated the obvious candidates (December 2026):

- **Stoat (ex-Revolt)** — a real Discord clone in Rust, but it needs MongoDB,
  Redis, RabbitMQ, S3 and LiveKit, is AGPL-3.0, and has no notion of a life
  engine, mood or memory inspection.
- **Spacebar** — Discord-API compatible, still immature, Postgres/Node.
- **LibreChat / Open WebUI / LobeHub** — polished LLM chats, but 0.3–1.3 GB
  RAM, ChatGPT-style, no presence or simulated time.
- **assistant-ui** — React primitives for an assistant thread, not a
  multi-human messenger.

Integrating any of them would cost more than the console and still not show
the part that matters. So the console is ours, small, and purpose-built. It is
also a showcase of the transport contract: any client can do the same over the
API.

Existing UIs are still welcome: the server exposes `/v1/models` and
`/v1/chat/completions`, so LibreChat, Open WebUI or any OpenAI-compatible
client can talk to `personoid/<id>`.

## Screens

One page, three columns:

- **Humans rail** — every human with a presence dot (online / idle / busy /
  asleep), current activity and mood label. The "You are" selector picks the
  peer identity used when sending messages, so the same human can be tested
  against several people and their relationship memories compared.
- **Conversation** — Discord-style thread for the selected human and peer:
  grouped messages, typing indicator, multi-part replies with realistic
  delays, and a "thinking" state.
- **Inspector** — a "Right now" panel (mood label, PAD bars, energy, activity,
  presence, consolidate action) above three tabs: profile (bio, values,
  interests, counters, timezone), memory (episodes with live strength bars,
  semantic facts, relationships with notes, archived toggle) and usage
  (turns, LLM calls, tokens, last consolidation).
- **Time bar** — simulated clock, scale selector (×1, ×60, ×3600, pause),
  and jump buttons (+1 h, +1 day). Jumping runs life catch-up and nightly
  consolidation immediately.

## Events

The console opens a WebSocket on `/api/events`. Server events:

```json
{"type":"typing","human":"lea","peer":"alex","state":"start"}
{"type":"message","human":"lea","peer":"alex","role":"assistant","text":"yeah","ts":1766500000000}
{"type":"life","human":"lea","presence":"asleep","activity":{"kind":"sleeping","label":"sleeping","started_at":1766498400000,"ends_at":1766527200000},"energy":0.4}
{"type":"mood","human":"lea","mood":{"pleasure":0.1,"arousal":-0.2,"dominance":0.0},"label":"calm"}
{"type":"clock","now":1766500000000,"scale":60,"paused":false}
{"type":"memory","human":"lea","reason":"consolidated"}
```

## Voice

The console is text-first for now. The server also exposes an end-to-end voice
turn (`POST /api/humans/{id}/conversation/{peer}/voice`, 16 kHz mono WAV in,
transcript + reply + timings + WAV chunks out); see [`voice.md`](voice.md). A
dedicated voice demo will live under `demo/voice/`.

## No build step

The console is plain ES modules, HTML and CSS. No `node_modules`, no bundler,
no runtime. The files are embedded into the server binary at compile time.
That keeps the one-binary promise and the security surface small. If the UI
grows enough to need a framework, it can move to Svelte/Vite behind the same
API; the contract, not the frontend, is the product.
