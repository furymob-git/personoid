# Architecture

personoid is split into two planes that never blur together:

- the **control plane** (this repository, pure Rust) owns identity, memory,
  life, mood, pacing and budgets. It is cheap: a human at rest costs no CPU.
- the **inference plane** is external. Text, embeddings, speech-to-text and
  text-to-speech run in dedicated processes or remote services behind HTTP
  interfaces. The runtime calls them only when a moment matters: answering,
  consolidating memories, optionally embedding text for semantic recall.

The models behind the control plane are documented in
[`research.md`](research.md).

This is what makes the library fast, local-first and provider-agnostic at the
same time. `personoid` contains no ML runtime.

## Data flow

```
          ┌── web console ──┐   ┌── terminal ──┐   ┌── OpenAI clients ──┐
          │ (demo/web/, WS) │   │   (pn-cli)   │   │  (/v1/chat/...)    │
          └────────┬────────┘   └──────┬───────┘   └─────────┬──────────┘
                   └───────────────────┴─────────────────────┘
                                       │
                              personoid-serve (axum)
                                       │
                    ┌──────────────────┴──────────────────┐
                    │           Human runtime             │
                    │  identity · mood · life · memory    │
                    └──────────────────┬──────────────────┘
                                       │  (only on turns / consolidation)
                    ┌──────────────────┴──────────────────┐
                    │ Llm + Embedder → openai-compat/mock │
                    └──────────────────┬──────────────────┘
                                       │ HTTP
                       llama-server · Ollama · cloud APIs

   voice path: mic frames → VAD/barge-in → STT → Human turn → chunked TTS
               → speaker (cpal transport); VAD is in-process (personoid-voice);
               STT/TTS are HTTP providers; console voice endpoint accepts WAV
```

## Crates

| Crate              | Responsibility                                             |
| ------------------ | ---------------------------------------------------------- |
| `personoid-core`   | Identity, traits, PAD mood, OCC appraisal, RNG, time helpers |
| `personoid-store`  | SQLite connection, schema migrations, key/value metadata   |
| `personoid-memory` | Episodic, semantic, relational memory; hybrid retrieval; decay |
| `personoid-life`   | Deterministic schedule, activities, energy, presence       |
| `personoid-mind`   | Prompt assembly, reply pacing, `Llm` and `Embedder` traits |
| `personoid-llm`    | OpenAI-compatible LLM + embeddings adapters, mock providers, config |
| `personoid-voice`  | Streaming VAD/endpointing, barge-in, STT/TTS adapters, cpal mic/speaker transport, voice latency |
| `personoid-eval`   | Offline 30-day memory and peer-relationship evaluation scenarios |
| `personoid`        | Facade `Human`: turns, state, consolidation                |
| `personoid-serve`  | HTTP + WebSocket API, voice endpoint, OpenAI facade, web assets |
| `pn-cli`           | `personoid` binary                                         |

The core crates (`core`, `memory`, `life`, `mind`) have no I/O beyond the
store and no network access. Platform adapters live outside them.

## Time

All core code receives time as an explicit `Millis` timestamp (Unix
milliseconds). Nothing in the core calls the system clock. This makes:

- catch-up after downtime trivial: advance life and mood from `updated_at` to
  `now` in one deterministic pass;
- the time machine possible: the server owns a `SimClock` (scale, pause,
  jump) and calls `Human::advance_to`;
- tests fast and reproducible.

## Budget rules

These are design rules, checked by tests and benchmarks, not aspirations:

| Resource | Rule |
| -------- | ---- |
| LLM calls | Only on a conversation turn and on nightly memory promotion. Life, mood, appraisal, decay, retrieval and pacing are deterministic. Embeddings are optional and never generative. |
| Voice calls | STT and TTS happen only on a voice turn. VAD, endpointing, barge-in, sentence chunking and latency measurement are local and deterministic; mocks cover offline use. |
| Tokens | Context is assembled under a hard budget (default 3 000 tokens). Stable identity block first, volatile memory and history last, so the server-side prompt cache hits. |
| RAM | A human holds its profile, a few SQLite rows and its SQLite connection. State lives on disk; SQLite memory-maps pages. |
| CPU | Life is O(1) per human per tick. Idle humans do no work; `personoid bench life` measures 1 000 humans at ~0.03% of one core on a 2 s ticker. |
| GPU | None in this repository. One shared inference endpoint serves all humans (parallel slots + KV cache). |
| Network | Zero egress by default. Providers are opt-in. No telemetry. |

## Storage layout

```
personoid-data/
├── config.toml                 # providers: chat, utility, embedding, voice (STT/TTS)
├── peers.toml                  # people the humans can talk to
└── humans/
    └── lea/
        ├── identity.toml       # portable profile
        └── memory.db           # SQLite: episodes, terms, vectors, facts, relations, log, meta
```

A human is a folder. Copy it, back it up, ship it.

## Server API

`personoid serve` exposes:

- `GET /api/overview` — simulated clock, peers, humans with presence and mood.
- `GET /api/humans/{id}` — identity, mood, life state, usage summary.
- `GET /api/humans/{id}/conversation/{peer}` — message history.
- `POST /api/humans/{id}/conversation/{peer}/messages` — send a message.
- `POST /api/humans/{id}/conversation/{peer}/voice` — 16 kHz mono WAV
  utterance in, transcript + reply + timing + WAV chunks out. See
  [`voice.md`](voice.md).
- `GET /api/humans/{id}/memory` — episodes with live strength, facts, relations.
- `GET /api/humans/{id}/usage` — token and call counters.
- `POST /api/humans/{id}/consolidate` — run consolidation now.
- `POST /api/time` — `{ "scale": 60 }`, `{ "paused": true }`,
  `{ "advance_ms": 86400000 }`.
- `WS /api/events` — `hello`, `typing`, `message`, `life`, `mood`, `clock`,
  `memory`, `error`.
- `GET /v1/models`, `POST /v1/chat/completions` — OpenAI-compatible facade
  (`model = "personoid/<id>"`, `user = <peer id>`).
