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

## Current status (v0.1.0-dev)

Delivered in the first drop:

- **M0** repository, conventions, CI, ADRs, licence.
- **M1** memory core with BM25 + optional hybrid embeddings, decay, recall
  reinforcement, archival, facts, relations, message log; integration tests
  and `personoid bench memory` (debug build, 20k episodes: ~0.1 ms/insert,
  ~9 ms p50 recall).
- **M2** identity, Big Five traits, PAD mood, OCC-style appraisal, circadian
  mood dynamics.
- **M3** deterministic life engine: schedule, activities, energy, presence,
  catch-up; the 1 000 idle-humans benchmark is still to automate.
- **M4** text loop: `Llm` + `Embedder` traits, OpenAI-compatible adapters,
  deterministic mock, prompt budget, research-grounded pacing, facade turns.
- **M5** `personoid-serve`, embedded console in `demo/web/`, demo humans,
  time machine, usage/memory inspector, OpenAI-compatible facade.
- **M6** per-peer relationship memory and sentiment already work; the console
  peer switch exercises them. Dedicated scenario eval still to write.

Not started: **M7** real-time voice, **M8** 30-day eval harness and packaging.
Spike A is covered by `personoid bench memory` and the memory tests; spikes B
(voice latency, AMD + NVIDIA) and C (1 000 idle humans) remain open.

## Planned spikes (before the milestones that depend on them)

- **A — memory lab**: seeded 30-day conversations, measure recall of important
  facts and forgetting of trivia. Early version lives in `crates/pn-cli`
  (`bench memory`) and the facade tests.
- **B — voice latency**: streaming whisper.cpp + LLM + piper on an AMD GPU
  (ROCm/Vulkan) and an NVIDIA GPU (CUDA). Go if p50 < 1 s local or with a
  fast hosted provider. Note: speech-to-text and text-to-speech stay external
  services; only VAD (ONNX) would run in-process for barge-in.
- **C — 1 000 idle humans**: loop the life engine only, measure CPU and RAM.

## Later, not committed

Discord adapter, web transport adapter, audio analysis, long-term fine-tuning,
multi-human group conversations.
