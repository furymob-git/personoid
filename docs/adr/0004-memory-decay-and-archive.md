# ADR 0004 — Forgetting is decay and archive, never deletion

- Status: accepted
- Date: 2026-12-24

## Context

Credible long-term memory requires forgetting unimportant details while keeping
what matters. Hard-deleting rows makes forgetting irreversible, untestable and
impossible to explain to a user.

## Decision

Episodes carry an importance, a recall count and a last-recalled timestamp.
Strength is a pure function of these and of time (Ebbinghaus-style exponential
decay). Recalling reinforces the memory. High-importance memories have a floor
below which they never decay. Anything else crossing the archive threshold is
marked archived and excluded from retrieval; it is never removed.

## Consequences

- Forgetting is inspectable and reproducible in simulation.
- A future explicit "forget" request can archive with a reason and keep an
  audit record.
- Storage grows with history; archival keeps retrieval cost bounded. A later
  compaction policy can fold archived rows without changing the model.
