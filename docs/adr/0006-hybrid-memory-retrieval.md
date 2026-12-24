# ADR 0006 — Hybrid retrieval with in-file embeddings, no vector database

- Status: accepted
- Date: 2026-12-24

## Context

Lexical BM25 misses paraphrases ("my cat" vs "feline"), while pure embedding
search loses exact names and rare terms. Research agents (Park et al. 2023)
retrieve with recency + importance + embedding cosine. We also want semantic
retrieval to stay local-first, cheap and optional. Options for vector storage:
SQLite extension `sqlite-vec`, embedded LanceDB, Qdrant server, or plain BLOBs
in our existing per-human SQLite file.

## Decision

- Keep one SQLite file per human and add an `episode_vectors` table
  (`episode_id`, `model`, `dims`, little-endian `f32` BLOB, `created_at`).
- Compute exact cosine in Rust over the active vectors of one human. Per-human
  memories are thousands to ~100k rows; exact scan is simple and adequate.
  LanceDB/sqlite-vec are escape hatches if one human grows to millions.
- Memory retrieval is hybrid: `score = w_text·BM25 + w_semantic·cosine +
  w_strength·strength·importance + w_recency·recency + w_relational·relational`.
  Without embeddings, `w_semantic = 0` and `w_text = 0.45` (BM25-only path);
  with embeddings, `w_text = 0.35` and `w_semantic = 0.25`.
- Embeddings are an optional provider tier `[llm.embedding]`, any
  OpenAI-compatible `/embeddings` endpoint or the deterministic `mock`
  hashed embedder. Query embedding happens at turn time; episode embeddings at
  write time and missing ones are backfilled in batches during consolidation.
  Embedding errors never fail a turn; retrieval falls back to BM25.

## Consequences

- Zero extra process, zero extra file, no ANN index to maintain.
- Vector query cost grows with memory size; at ~100k active episodes it is a
  few milliseconds on a laptop. BM25 candidate prefiltering can be added later
  if needed.
- Changing embedding model changes vector dimensions; vectors with mismatched
  dimensions are skipped until re-embedded (`episode_vectors.model` records
  which model produced them).
- `sqlite-vec` can replace the in-Rust scan later without changing the schema
  or the scoring formula.
