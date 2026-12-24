# personoid

Artificial humans you can host yourself: a stable identity, a memory that fades
like ours, relationships that evolve with each person they meet, and a life that
keeps going while nobody is talking to them.

personoid is not a chatbot and not an API wrapper. It is a runtime that builds
beings:

- **Memory** — episodic, semantic and relational layers, with decay, recall
  reinforcement, nightly consolidation and optional hybrid retrieval (BM25 +
  embeddings stored in the same SQLite file).
- **Identity** — traits, values, speaking style, circadian rhythm, mood (PAD)
  fed by OCC-style appraisal.
- **Life** — deterministic activities, sleep, energy and presence; no LLM calls
  just to breathe.
- **Conversation** — research-grounded pacing (reading, planning, typing,
  bursts), multi-part messages, mood-driven tone.
- **Inference is pluggable** — local (llama.cpp, Ollama, LM Studio) or online
  (any OpenAI-compatible endpoint). The runtime does no inference itself.
- **Local-first** — all state lives in `humans/<id>/` as plain files and SQLite.
- **Voice** — optional real-time pipeline: in-process VAD/endpointing and
  barge-in, OpenAI-compatible streaming STT/TTS, per-human voice, `cpal`
  microphone/speaker client (`personoid voice`), latency benchmark and a WAV
  HTTP endpoint.
- **Test console** — a dependency-free web UI in `demo/web/`, served by the
  single `personoid` binary, verified by a real-browser smoke test.
- **Offline evals and benchmarks** — 30-day memory and peer-relationship
  scenarios, memory/voice/life benchmarks.

## Status

Early development, milestone by milestone. The roadmap lives in
[`docs/roadmap.md`](docs/roadmap.md).

## Quick start

Requires Rust stable (see `rust-toolchain.toml`).

```sh
cargo run -p pn-cli -- init
cargo run -p pn-cli -- serve
```

Open <http://127.0.0.1:4242>. `init` creates `personoid-data/` with three demo
humans (Lea, Theo, Ines), two simulated peers (Alex, Sam) and a config file.

Without an LLM endpoint configured, the runtime uses a deterministic mock so the
whole stack is testable offline. To connect a real model, edit
`personoid-data/config.toml`:

```toml
[llm.chat]
provider = "openai-compat"
base_url = "http://127.0.0.1:8080/v1"
model = "qwen2.5-7b-instruct"
# api_key_env = "PERSONOID_LLM_API_KEY"   # for online providers
```

## CLI

```sh
personoid init [--root personoid-data]        # create root, demo humans, peers, config
personoid list                                # list humans
personoid chat lea --as alex                  # talk in the terminal
personoid mem lea                             # inspect memory
personoid consolidate lea                     # run decay + consolidation now
personoid advance lea 2                       # simulate 2 days forward
personoid voice --list-devices                # audio devices (mic/speaker)
personoid voice --probe                       # verify capture + playback callbacks
personoid voice lea --as alex                 # real-time mic/speaker conversation
personoid bench memory [--episodes 20000]     # memory insert/recall benchmark
personoid bench voice [--audio input.wav]     # voice turn latency benchmark
personoid bench life [--humans 1000]          # idle life-engine cost
personoid bench eval [--json]                 # 30-day memory + relationship evals
personoid serve [--port 4242]                 # API + web console + voice endpoint
```

Browser smoke test (zero npm dependencies, uses a local Chromium browser):

```sh
cargo build -p pn-cli
node scripts/browser-smoke.mjs
```

## Documentation

- [Architecture](docs/architecture.md)
- [Memory model](docs/memory.md)
- [Voice](docs/voice.md)
- [Evaluations and benchmarks](docs/evals.md)
- [Research notes](docs/research.md)
- [Test console](docs/console.md) and [`demo/`](demo/README.md)
- [Scope](docs/ethics.md)
- [Roadmap](docs/roadmap.md)
- [ADRs](docs/adr/)
- [Contributing](CONTRIBUTING.md)

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
