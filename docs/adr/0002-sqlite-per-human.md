# ADR 0002 — One SQLite database per human

- Status: accepted
- Date: 2026-12-24

## Context

Memory needs durable storage, text search, relational queries (relations,
facts), and a portable representation of a human. Candidates: PostgreSQL,
embedded KV stores (redb, sled), JSON files, SQLite.

## Decision

One SQLite database per human (`humans/<id>/memory.db`), accessed through
`rusqlite` with the bundled SQLite, plus a versioned migration table. Retrieval
uses a hand-written BM25 over an inverted index table (`episode_terms`) rather
than FTS5, for predictable tokenisation, weighting and portability.

## Consequences

- A human is a folder: copy, back up, ship, reset. No server to run.
- Plain SQL makes inspection and debugging trivial (and the web console reads
  it through the API).
- Storing episodes, terms, facts, relations, messages and metadata in one file
  keeps transactions simple.
- Write concurrency is per human; the server serialises access per human with
  an async mutex. That matches the domain: one human has one attention.
- SQLite scales to millions of rows; per-human databases stay small.
