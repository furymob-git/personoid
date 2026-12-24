# Memory model

Memory is the foundation of the project. Everything else is built on top of
it, so the model is deliberately simple to explain and cheap to run.

## Layers

1. **Working memory** — the current prompt: recent messages, retrieved
   episodes and facts, trimmed to a token budget. Could be as short as 50 ms of
   context; never a database.
2. **Episodic** — events with a timestamp, content, participants, an importance
   in `[0, 1]` and a valence in `[-1, 1]`. The source of truth. Episodes are
   never deleted; forgotten ones are archived.
3. **Semantic** — compact facts distilled from important episodes by the
   consolidation pass ("Lea has a brother in Lyon", "I hate crowds").
4. **Relational** — per peer: sentiment, familiarity, interaction count, last
   contact, and facts specific to that person. This is "what I know about you",
   and it is the strongest retrieval signal when talking to someone familiar.

## Forgetting

Forgetting is a continuous, deterministic function of time:

```
anchor     = max(occurred_at, last_recalled_at)
tau(kind)  = base_tau(kind) * (1 + 0.2 * min(recalls, 10))
strength   = max(importance * exp(-age_days / tau), floor)
floor      = 0.4 * importance   if importance >= 0.75   (pinned memories)
           = 0                   otherwise
```

- `base_tau` is 14 days for conversations, 10 for activities, 21 for
  reflections.
- Recalling an episode increments `recalls` and moves `last_recalled_at` to
  now, so memory strengthens with use (spaced repetition in reverse).
- Episodes that are not pinned and whose strength falls below `0.03` are
  archived during consolidation. They stay in SQLite and can be recovered or
  inspected, but are no longer retrieved.
- Old messages in the raw conversation log are trimmed by the prompt builder,
  never by the memory engine.

## Retrieval

```
score = w_text * text + w_semantic * semantic
      + 0.25 * (strength * importance) + 0.15 * recency + 0.25 * relational
```

- **text** — BM25 over the episode terms, computed from an inverted index in
  SQLite (`episode_terms`, covering index on `term, episode_id, tf, doc_len`),
  so a query touches only the posting lists of its terms. `k1 = 1.2`,
  `b = 0.75`, normalised to `[0, 1]`. `w_text = 0.45` without embeddings,
  `0.35` with embeddings.
- **semantic** — cosine similarity between the query embedding and episode
  embeddings stored in `episode_vectors` (same SQLite file), normalised to
  `[0, 1]` by the best match. `w_semantic = 0.25` when `[llm.embedding]` is
  configured, `0` otherwise.
- **strength** — current decayed strength times intrinsic importance.
- **recency** — `exp(-age_days / 30)`.
- **relational** — `0.35 + 0.1 * familiarity` when the episode includes the
  current peer, else `0`.
- Candidates are the union of the strongest BM25 matches, semantic neighbours
  and recent episodes of the current peer. The best `k` are hydrated into the
  prompt until the token budget is full; ties are broken by importance then
  recency.

Embeddings are optional: with no embedding provider, retrieval is purely
lexical and every test still passes. With a provider, the query is embedded
once per turn, the episode once at write time, and missing episode vectors are
backfilled in batches during consolidation (32 per pass). Embedding failures
never fail a turn. See `docs/adr/0006-hybrid-memory-retrieval.md` and
`docs/research.md` for the reasoning and sources.

## Consolidation

Runs when the human is asleep (or on demand), once per simulated day:

1. **Deterministic** — decay, archive, normalise. No LLM.
2. **Backfill** — episodes missing an embedding get one in batches of 32 when
   an embedding provider is configured. No LLM call, no generation.
3. **Promotion** — the highest-strength unpromoted episodes are sent to the
   *utility* LLM tier in a single batch, which returns short factual statements
   as JSON. Facts are deduplicated and stored. Without a utility model
   configured, this step is skipped; episodic memory still works.

## Temporal event log

The `messages` table stores the raw conversation for display and prompt
history. Episodes are derived memories: one exchange produces one episode with
both participants. The log is not memory; memory can outlive it.

## Deletion

There is no API for deleting a memory yet. This is intentional: forgetting
must look like decay, not like a hole. A future `forget` operation will archive
with a reason and record the request in the audit trail (see
`docs/adr/0004-memory-decay-and-archive.md`).
