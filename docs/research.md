# Research notes

personoid implements known models from cognitive science and human-agent
research rather than ad-hoc heuristics. This page records what we borrowed,
what we changed for cost/latency, and where the code lives.

## Memory

### Retrieval: recency + importance + relevance

Generative Agents (Park et al., UIST 2023, [arXiv:2304.03442](https://arxiv.org/abs/2304.03442))
scores memories as the sum of min-max normalised **recency**, **importance**
and **relevance**:

- recency decays exponentially per hour since last access (0.995);
- importance is fixed at creation (they ask an LLM for a 1–10 score);
- relevance is cosine similarity between embeddings of the memory and of the
  current query.

They also add periodic **reflection**: clusters of memories are synthesised
into higher-level thoughts that enter the same stream.

What personoid does (`crates/personoid-memory`, `docs/memory.md`):

- recency decays exponentially (30-day half-life signal), access resets the
  clock and increments a recall counter;
- importance is estimated deterministically at creation (no LLM call on the
  hot path) and can be refined by promotion;
- relevance is **hybrid**: BM25 over an in-SQLite inverted index, plus cosine
  over embeddings when an embedding provider is configured;
- relationships add a fifth signal: memories involving the current peer score
  higher, scaled by familiarity;
- consolidation promotes important episodes to semantic facts through the
  optional utility tier — the equivalent of reflections.

### Forgetting: exponential vs power law

Ebbinghaus-style exponential decay is what we ship per memory
(`strength = importance · exp(-age/τ)`), with a floor for pinned memories and
`τ` slowed by recalls. ACT-R's base-level learning (Anderson & Schooler 1991;
ACT-R reference manual) uses a power law:

```
B_i = ln( Σ_j t_j^(-d) ),  d ≈ 0.5
```

where `t_j` is the age of each presentation/retrieval. It captures the spacing
effect and the long tail of memory performance better than a single
exponential. Moving to it needs the full recall history (one row per recall)
rather than `recalls`/`last_recalled_at`; it is the planned follow-up in
`docs/adr/0004-memory-decay-and-archive.md`. Keeping the current closed-form
`strength_at(now)` also makes the decay a pure function, trivial to replay in
tests and in the time machine.

## Affective model

- **Big Five (OCEAN)** for personality (Digman 1990): five traits in `[0, 1]`,
  stored in `identity.toml`, used for mood baseline, activity weights, pacing
  and appraisal modulation.
- **OCC appraisal** (Ortony, Clore & Collins 1988): emotions result from
  appraising an event's desirability, agency and object with respect to goals
  and standards.
- **PAD mood** (Mehrabian): continuous Pleasure–Arousal–Dominance state,
  mid-term compared to emotions.
- **ALMA** (Gebhard 2005, [PDF](https://alma.dfki.de/papers/aamas05.pdf))
  integrates the three: OCC emotions map to PAD octants; personality modulates
  intensities; moods decay towards a baseline.

What personoid does (`crates/personoid-core/src/appraisal.rs`): a compact OCC
appraisal maps the incoming message (valence, estimated importance,
relationship sentiment/familiarity) to one of 15 emotions, each with a PAD
delta. `apply_appraisal` modulates intensity with extraversion, agreeableness
and neuroticism and writes into the mood. Mood then decays towards the
personality baseline plus a circadian term over simulated time (6 h
half-life), which is the ALMA idea of short emotions feeding a slower mood.

**PSI theory** (Dörner & Güss 2013) motivates needs-driven activity selection;
our life engine currently uses time-of-day + traits + circadian windows. Adding
explicit needs (energy, social, curiosity, stimulation) as persistent drives is
on the roadmap.

## Rhythm of the day

The life engine in `crates/personoid-life` is a pure function of identity and
timestamp: circadian awake/sleep window, energy declining through the awake
period with an after-lunch dip and recovering during sleep, and a weighted
activity schedule driven by weekday, time of day and traits. Because it is a
closed form, a 30-day catch-up is O(1) and costs no LLM call.

## Response timing

Human turn-taking research:

- Stivers et al. (PNAS 2009): across 10 languages, turn gaps peak around
  0–200 ms, with a cross-language median near 100 ms and a right-skewed
  distribution.
- Levinson & Torreira (Frontiers in Psychology 2015): gaps are far shorter
  than planning + production latency because listeners plan while the other
  person talks; this is why overlap in speech is minimal yet gaps are tiny.
- In speech, response delays are right-skewed; in text, the human "typing
  indicator" period is dominated by reading, planning and typing in sequence.

What personoid does (`crates/personoid-mind/src/pacing.rs`):

- reading time ≈ 230 ms per incoming word (capped for long messages);
- planning delay is log-normal, slower for introverts, neurotic, tired humans
  and questions;
- typing time from `typing_wpm` (5 chars/word) with log-normal variance,
  modulated by mood speed factor and energy;
- reply split into short messages (burstiness) with short pauses between them;
- all randomness is seeded by the human and the turn timestamp, so pacing is
  reproducible.

For real-time voice the target is different: response launch should approach
the human 100–200 ms gap for backchannels, with the first audio within ~1 s end
to end. That milestone (voice) is not implemented yet; the design budget is in
`docs/architecture.md`.

## Vector storage

Options evaluated in December 2026: `sqlite-vec`, LanceDB, Qdrant.

- **sqlite-vec**: SQLite extension, exact brute-force KNN, in the same `.db`
  file, pre-1.0; a 100k-vector benchmark puts it ~55 ms per query on an M2
  laptop while in-memory HNSW is sub-ms. Memory per process is the lowest
  (~77 MB in one test vs ~700 MB LanceDB and ~2.9 GB Qdrant local).
- **LanceDB**: embedded columnar format in Rust, real ANN indexes (IVF-PQ,
  HNSW), versioning; heavier and aimed at larger corpora.
- **Qdrant**: server with HNSW, quantization, filtering; the right answer when
  memory becomes shared infrastructure, not for one human per folder.

Decision (`docs/adr/0006-hybrid-memory-retrieval.md`): store embeddings as
BLOBs in the human's existing SQLite file and compute exact cosine in Rust
when an embedding tier is configured. For per-human memories (thousands to
~100k episodes) it is simple, dependency-free and fast enough; BM25 is always
available and the only path when no embedder is configured.

## Sources

- Park et al. 2023, *Generative Agents: Interactive Simulacra of Human Behavior* — https://arxiv.org/abs/2304.03442
- Anderson & Schooler 1991; ACT-R 7.30 reference manual — https://act-r.psy.cmu.edu/actr7.x/reference-manual.pdf
- Ortony, Clore & Collins 1988, *The Cognitive Structure of Emotions*
- Mehrabian, PAD model
- Gebhard 2005, *ALMA — A Layered Model of Affect* — https://alma.dfki.de/papers/aamas05.pdf
- Dörner & Güss 2013, *PSI: A Computational Architecture of Cognition, Motivation, and Emotion* — https://journals.sagepub.com/doi/10.1037/a0032947
- Stivers et al. 2009, *Universals and cultural variation in turn-taking in conversation* — https://www.pnas.org/content/106/26/10587.full
- Levinson & Torreira 2015, *Timing in turn-taking and its implications for processing models of language* — https://www.frontiersin.org/journals/psychology/articles/10.3389/fpsyg.2015.00731/full
- sqlite-vec — https://github.com/asg017/sqlite-vec
- LanceDB — https://github.com/lancedb/lancedb
