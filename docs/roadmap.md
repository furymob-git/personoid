# Roadmap

Milestones are vertical slices with an exit test. A milestone is done when the
exit test exists in CI or is written down here with its measurement.

| #  | Milestone | Contents | Exit test |
| -- | --------- | -------- | --------- |
| M0 | Repository | Workspace, conventions, CI, ADRs | `cargo test` green, repo public and clean |
| M1 | Memory core | Episodic, BM25 retrieval, decay, recall reinforcement, archive, facts, relations, message log | Unit + integration tests; benchmark: insert < 1 ms, recall < 10 ms at 20k episodes |
| M2 | Identity & mood | Profiles, traits, PAD mood, deterministic dynamics | Mood responds to events and returns to baseline; drift bounded |
| M3 | Life | Schedule, activities, energy, presence, catch-up | Deterministic for a fixed seed; x1e3 idle humans cost no measurable CPU |
| M4 | Text loop | `Llm` trait, OpenAI-compatible adapter, mock, prompt budget, pacing, facade turns | Conversation with persistent memory across sessions |
| M5 | Test console | `personoid-serve`, embedded web UI, demo humans, time machine, usage panel, `/v1` facade | Talk to a human in the browser, inspect its memory, jump a day |
| M6 | Relations | Per-peer memory separation, evolving rapport | Same human with two peers keeps distinct memories and sentiments |
| M7 | Real-time voice | VAD, streaming STT/TTS, barge-in, per-human voice | p50 < 1 s on the reference setup (AMD and NVIDIA configs) |
| M8 | Hardening | 30-day eval harness, docs, packaging, v0.1.0 | Evals green, tag `v0.1.0` |

## Current status (v0.1.0)

- **M0** repository, conventions, CI, ADRs, Apache-2.0 licence, release
  workflow and `v0.1.0` tag.
- **M1** memory core with BM25 + optional hybrid embeddings, decay, recall
  reinforcement, archival, facts, relations, message log; integration tests
  and `personoid bench memory` (debug build, 20k episodes: ~0.1 ms/insert,
  ~9 ms p50 recall).
- **M2** identity, Big Five traits, PAD mood, OCC-style appraisal, circadian
  mood dynamics.
- **M3** deterministic life engine: schedule, activities, energy, presence,
  catch-up. `personoid bench life` measures 1 000 idle humans at ~0.03% of one
  core on a 2 s ticker and ~328 KiB of Rust state.
- **M4** text loop: `Llm` + `Embedder` traits, OpenAI-compatible adapters,
  deterministic mock, prompt budget, research-grounded pacing, facade turns.
- **M5** `personoid-serve`, embedded console in `demo/web/`, demo humans,
  time machine, usage/memory inspector, OpenAI-compatible facade, real-browser
  smoke test (`scripts/browser-smoke.mjs`).
- **M6** per-peer relationship memory, sentiment and logs, covered by the
  `peer_relationships` eval scenario.
- **M7** voice pipeline (`personoid-voice`): adaptive VAD + endpointing,
  barge-in detection, OpenAI-compatible STT/TTS adapters with mocks,
  per-human voice, sentence-chunked TTS, WAV server endpoint, real-time
  `cpal` microphone/speaker transport (`personoid voice`, devices list/probe)
  and `personoid bench voice --audio`. Measured on the AMD reference setup
  (Ryzen 7 5800X3D, RX 9060 XT Vulkan, Qwen2.5-1.5B-Instruct Q4_K_M,
  whisper.cpp base.en CPU, Piper CPU, real spoken input): **p50 542.8 ms**,
  p95 562.1 ms, max 570.6 ms over 20 turns (repeat run p50 547.7 ms); budget
  < 1 s passed. NVIDIA CUDA numbers remain open (no NVIDIA GPU on this machine).
- **M8** 30-day memory and peer-relationship eval harness (`personoid bench
  eval`), automated life benchmark, browser smoke test, docs, release
  packaging and `v0.1.0` tag.

## Planned spikes

- **A — memory lab**: covered by `personoid bench eval`
  (`memory_30_days` + `peer_relationships`) and `personoid bench memory`.
- **B — voice latency**: AMD/Vulkan reference measured at p50 542.8 ms with
  real endpoints (see [`voice.md`](voice.md)); the criterion p50 < 1 s passes
  on that setup. Repeat the same `personoid bench voice --audio ...` command
  on an NVIDIA CUDA setup and record the numbers. Speech-to-text and
  text-to-speech stay external services; VAD runs in-process (ONNX Silero can
  replace the energy VAD behind the `Vad` trait).
- **C — 1 000 idle humans**: automated in `personoid bench life`; measured
  cost is well below a tenth of a percent of one core.

## Later, not committed

Discord adapter, web transport adapter, audio analysis, long-term fine-tuning,
multi-human group conversations.
