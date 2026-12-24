# Contributing

Thanks for wanting to make personoid better. This document is the short version
of how we work; if something is unclear, open an issue.

## Ground rules

- Be decent to each other. See [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
- Design before code for anything structural: write an ADR first, then open a
  draft PR.
- No feature lands without tests and without an update to the docs it touches.
- Do not add an LLM call where deterministic code will do. That is the core
  performance and cost principle of the project, see `docs/architecture.md`.

## Repository layout

| Path                     | What it is                                              |
| ------------------------ | ------------------------------------------------------- |
| `crates/personoid-core`  | Identity, personality, mood, time and deterministic RNG |
| `crates/personoid-store` | SQLite persistence, schema and migrations               |
| `crates/personoid-memory`| Episodic, semantic and relational memory                |
| `crates/personoid-life`  | Circadian rhythm, activities, energy, presence          |
| `crates/personoid-mind`  | Prompt assembly, pacing, the `Llm` trait                |
| `crates/personoid-llm`   | OpenAI-compatible provider adapter and config           |
| `crates/personoid`       | Public facade: `Human`, turns, consolidation            |
| `crates/personoid-serve` | HTTP/WS server, OpenAI-compatible facade, web assets    |
| `crates/pn-cli`          | The `personoid` binary                                  |
| `demo/`                  | Test/demo interfaces; `demo/web/` is the embedded console |
| `examples/humans/`       | Demo identities                                         |
| `docs/`                  | Architecture, ADRs, roadmap                             |

## Branches

`main` is protected: CI must be green and history is linear. Work happens on
short-lived branches named `type/short-slug`:

- `feat/memory-consolidation`
- `fix/voice-bargein`
- `docs/adr-0007-...`
- `chore/ci-matrix`
- `spike/latency-bench` (throwaway; deleted after the result is written down)

Branches are rebased on `main` before review. Merges are squash merges, one
logical change per PR.

## Commits

[Conventional Commits](https://www.conventionalcommits.org/), scope is the
crate without the `personoid-` prefix or the area (`repo`, `ci`, `web`, `docs`):

```
feat(memory): consolidate episodic events during sleep
fix(life): keep energy continuous across midnight
docs(adr): record sqlite as the storage engine
```

Rules:

- Imperative subject, lower case, no trailing period, 72 characters max.
- One logical change per commit. If the body needs "and", split it.
- The body explains *why*, not *what* — the diff already says what.
- Reference issues with `Refs #12` or `Closes #12`.
- No generated-signature noise, no "update files", no emoji.

## Pull requests

The [PR template](.github/PULL_REQUEST_TEMPLATE.md) is a checklist, not a
formality:

- Tests cover the new behaviour and the existing suite is green.
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`
  and `cargo test --workspace` pass.
- Benchmarks or usage numbers are attached when the change affects hot paths
  (memory recall, prompt building, tick loop).
- Docs and `CHANGELOG.md` (under `Unreleased`) are updated.
- A structural decision comes with an ADR in `docs/adr/`.
- Demo changes keep the web console dependency-free (`demo/web/` has no build
  step). New demos go in their own folder under `demo/`.

Review focus: correctness first, then clarity, then performance. A review
comment that says "why" beats a style nit. Reviewers approve; authors squash.

## Code style

- Follow the surrounding code. `rustfmt` and `clippy` settle the rest.
- Comments explain intent and invariants. Do not restate the line below.
- Prefer small modules with one job over clever abstractions.
- All randomness is seeded and reproducible (`personoid_core::rng`). Never use
  wall-clock time or unseeded RNG inside the core crates; time is passed in as
  `Millis`.
- No `unwrap()` in library code outside tests. No `panic!` for user input.
- Public API gets `///` docs; internal helpers get a comment only when non
  obvious.
- Avoid new dependencies. If one is needed, justify it in the PR description.

## Tests

- Unit tests live next to the code.
- Integration tests for the facade live in `crates/personoid/tests/`.
- Time-dependent behaviour is tested with injected timestamps and fixed seeds;
  tests never sleep.
- Every LLM-dependent test uses a scripted mock; the suite must pass offline.

## Releasing

1. Move `CHANGELOG.md` entries from `Unreleased` to the new version.
2. Bump workspace version in `Cargo.toml`.
3. Tag `vX.Y.Z` and push the tag; CI attaches the release.
