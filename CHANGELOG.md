# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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
