# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Real-time audio transport in `personoid-voice` (`cpal`): microphone capture
  resampled to 16 kHz mono frames, speaker playback queue cleared on barge-in,
  device enumeration/selection/probe.
- `personoid voice <human>` terminal client with live VAD, streamed sentence
  TTS, barge-in with onset replay, `--list-devices` and `--probe`.
- `personoid bench voice --audio <wav>` for real spoken input; reference AMD
  measurement (Vulkan RX 9060 XT + whisper.cpp base.en + Piper): p50 542.8 ms
  (p95 562.1 ms).
- `scripts/piper-openai-server.py` reference OpenAI-compatible Piper wrapper.

## [0.1.0] - 2026-12-24

### Added

- Workspace layout, conventions, CI and ADRs.
- Core types: identity, personality, PAD mood, deterministic RNG, time helpers.
- SQLite store with versioned migrations.
- Memory engine: episodic memory with BM25 retrieval, decay, recall
  reinforcement, archival, semantic facts, relationship memory and message log.
- Hybrid retrieval: optional embedding tier, vectors stored in-file (SQLite
  BLOB + exact cosine), batch backfill during consolidation, BM25 fallback.
- OCC-style appraisal mapped to PAD mood, modulated by Big Five traits.
- Research-grounded pacing: reading time, log-normal planning and typing
  delays, bursts, mood and energy modulation.
- Life engine: deterministic circadian schedule, activities, energy and
  presence.
- Mind: prompt assembly under a token budget, reply pacing and splitting.
- OpenAI-compatible LLM and embedding adapters with chat, utility and
  embedding tiers, plus deterministic mock providers.
- Facade `Human`: turns, appraisal-driven mood, hybrid memory, consolidation.
- `personoid` CLI: init, seed, list, chat, memory inspection, consolidation,
  time advance, benchmark, serve.
- Web console in `demo/web/`: Discord-style test interface with presence,
  typing bursts, inspector, time machine and usage counters.
- OpenAI-compatible facade (`/v1/models`, `/v1/chat/completions`).
- Demo humans (Lea, Theo, Ines) and simulated peers.
- Voice pipeline (`personoid-voice`): adaptive energy VAD and endpointing,
  barge-in detection, OpenAI-compatible STT/TTS adapters with deterministic
  mocks, per-human voice settings, sentence-chunked TTS and latency metrics.
- Voice HTTP endpoint (`POST /api/humans/{id}/conversation/{peer}/voice`).
- Evaluation harness (`personoid-eval`): 30-day memory dynamics and
  peer-relationship scenarios.
- Benchmarks: `personoid bench voice`, `personoid bench life`,
  `personoid bench eval`.
- Browser smoke test driven over the DevTools protocol with zero npm
  dependencies (`scripts/browser-smoke.mjs`).
- Release packaging workflow with archives and SHA256 checksums.
- ADRs 0008 (file formats) and 0009 (voice pipeline).
- Documentation for voice, evaluations and benchmarks.
