# ADR 0005 — Test console is a dependency-free web app

- Status: accepted
- Date: 2026-12-24

## Context

We need a clean, Discord-like test interface for the runtime: presence, typing
bursts, memory inspection, time controls and multi-peer testing. We evaluated
existing Discord clones and LLM chat UIs (see `docs/console.md`); none fit
without heavy infrastructure or missing the core features.

Options for our own console: Svelte/Vite SPA, React, or plain ES modules served
directly.

## Decision

Plain ES modules, HTML and CSS in `demo/web/`, embedded into the `personoid`
binary with `rust-embed`. No npm, no bundler, no Node runtime, no build step.
The server API and WebSocket events are the contract; the console is a client
of it. Demos are grouped under `demo/` so other interfaces (voice, Discord
sandbox, ...) can be added later without mixing with the runtime crates.

## Consequences

- `cargo build` is enough to get a working UI, offline, in one binary.
- Zero dependency supply chain and tiny payload.
- Less component tooling than a framework; acceptable for a focused console.
- If the UI later outgrows this, it can be replaced by a framework app behind
  the same API without touching the runtime.
