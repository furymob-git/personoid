# ADR 0007 — OCC appraisal feeding PAD mood

- Status: accepted
- Date: 2026-12-24

## Context

A valence score alone ("positive/negative") gives a flat emotional life: being
thanked, being insulted and hearing a sad story would all just move one
pleasure number. The affective computing literature separates short emotions
from mid-term mood and gives a standard way to link them: OCC appraisal
emotions mapped into PAD space, integrated by ALMA (Gebhard 2005), with Big
Five traits modulating intensity.

## Decision

- A deterministic OCC-style appraisal in `personoid-core::appraisal` turns a
  message into a compact emotion (joy, distress, satisfaction,
  disappointment, gratitude, anger, reproach, admiration, love, hope, relief,
  pride, shame, fear, neutral), an intensity in `[0, 1]` and a PAD delta.
- Inputs: lexicon valence, deterministic importance estimate, prior
  relationship sentiment and familiarity, and small English cue lists for
  gratitude, affection, apology, fear, relief, pride, shame, future hope.
- `apply_appraisal` modulates the delta by personality (extraversion and
  agreeableness amplify positive affect, neuroticism amplifies negative
  affect, agreeableness softens anger) and adds it to the PAD mood.
- Mood decays towards the personality baseline plus a circadian term over
  time (`evolve_mood`, 6 h half-life); the last emotion is stored in human
  state and the turn response. No LLM call is involved.

## Consequences

- Emotions are cheap, deterministic and testable.
- Cue lists are English and intentionally small; a future upgrade can replace
  the lexicon path with an optional structured LLM appraisal or add per-language
  cue packs, keeping the same `Appraisal` type and PAD mapping.
- The OCC→PAD table is approximate (inspired by ALMA), not a claim of exact
  psychological fidelity.
