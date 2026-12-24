# ADR 0008 — TOML for human-edited files, JSON for machine surfaces

- Status: accepted
- Date: 2026-12-24

## Context

The repository stores data in several places: identities, configuration and
peers edited by users; HTTP/WebSocket payloads and persisted runtime state
produced by code; memory in SQLite. Candidates for the human-edited files
were TOML, YAML and JSON.

## Decision

- **TOML** for every file a person is expected to read or edit:
  `identity.toml`, `config.toml`, `peers.toml`.
- **JSON** for machine surfaces: REST/WebSocket API, OpenAI-compatible
  requests and responses, and small runtime state blobs stored in the SQLite
  `kv` table.
- **SQLite** for memory and logs.

## Why TOML (and not YAML or JSON) for human-edited files

- Comments are allowed, which matters for a config exposing providers.
- Multiline strings (`"""`) make bios pleasant without escaping.
- No significant whitespace and no YAML scalar ambiguities (`no`, `on`,
  version numbers, implicit typing).
- First-class in the Rust ecosystem (Cargo itself), typed deserialisation with
  `serde` and `deny_unknown_fields`, so typos do not silently change a human.
- The structures are shallow (a flat profile, a few provider tables); YAML's
  nested-data strengths bring nothing here.

JSON remains the right choice where code is the reader or writer: dense,
unambiguous, universally supported by HTTP clients and OpenAI-compatible
tooling.

## Consequences

- A future export/import tool can emit JSON too, but the on-disk portable
  format for a human stays TOML next to `memory.db`.
- Schema evolution for TOML profiles is handled by `serde` defaults and
  validation in `Identity::validate`; unknown top-level keys are rejected.
