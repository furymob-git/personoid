# Evaluations and benchmarks

All checks are deterministic, offline and runnable from one binary. They are
part of CI and print machine-readable evidence.

## Scenarios (`personoid bench eval`)

`crates/personoid-eval` runs two scenarios and fails with a non-zero exit code
if any check fails. `--json` prints the full report, including the recalled
texts for every query.

### `memory_30_days`

Simulates a month of daily conversation between Lea and Alex with the
deterministic mock model and hashed mock embeddings, nightly decay and
consolidation:

- five important personal facts are planted on days 1, 3, 5, 9 and 14 and
  reviewed periodically ("do you remember ...?") so recall re-activates them;
- two unique low-importance small-talk episodes (importance 0.22) are added
  every day and never mentioned again;
- every night the memory is consolidated while Lea sleeps;
- at the end of day 30 the five facts are queried and all episodes are
  measured.

Checks:

| Check | Threshold |
| ----- | --------- |
| `important_facts_recalled_at_3` | all 5 facts in the top 3 results |
| `important_facts_not_archived` | none of the 5 archived |
| `important_facts_remain_resilient` | mean strength > 0.35 and minimum > 0.25 |
| `trivia_fades` | trivia mean < 0.2 and < 60% of the facts' mean |
| `old_trivia_is_mostly_forgotten` | at least 35% of trivia below 0.1 strength |

Current result:

```
memory_30_days: PASS
  [ok] important_facts_recalled_at_3 — 5/5 facts in the top 3
  [ok] important_facts_not_archived — 0 archived of 5 planted facts
  [ok] important_facts_remain_resilient — mean strength 0.555, minimum 0.449 (reviewed 14 times)
  [ok] trivia_fades — trivia mean strength 0.090 vs facts 0.555
  [ok] old_trivia_is_mostly_forgotten — 38/60 trivia episodes below 0.1 strength (63%), 1 archived
```

The scenario measures memory dynamics (retrieval, recall reinforcement, decay,
consolidation and embeddings). It does not measure LLM fact-extraction quality;
that needs a real utility model and is a separate evaluation when one is
available.

### `peer_relationships`

Six warm turns with Alex and six hostile turns with Sam check that the same
human keeps:

- distinct sentiment (Alex > +0.3, Sam < -0.3);
- separate interaction counts;
- separate message logs with no cross-leak of the other peer's details;
- peer-ranked recall (Alex's cat is recalled from Alex's memories, Sam's dog
  from Sam's).

Current result:

```
peer_relationships: PASS
  [ok] separate_sentiment — alex sentiment +0.66, sam sentiment -0.79
  [ok] separate_interaction_counts — alex 6 interactions, sam 6 interactions
  [ok] separate_message_logs — alex 12 messages (rocket leak: false), sam 12 messages (pixel leak: false)
  [ok] recall_prefers_current_peer — pixel top source 'alex', rocket top source 'sam'
```

## Benchmarks

```sh
personoid bench memory --episodes 20000 --queries 100
personoid bench life --humans 1000 --ticks 720
personoid bench voice --turns 20 --stt-ms 250 --tts-ms 120
personoid bench voice --turns 20 --audio spoken-input.wav   # real endpoints
```

The real-endpoint reference measurement on the AMD Vulkan setup (p50 542.8 ms
over 20 turns with whisper.cpp base.en, Qwen2.5-1.5B-Instruct on RX 9060 XT
and Piper) is documented in [`voice.md`](voice.md), along with the terminal
microphone/speaker client and its `--probe` check.

Reference output on the development machine (Windows, debug build):

```
memory benchmark (in-memory SQLite, 20000 episodes)
  insert: 0.109 ms/episode
  recall: p50 9.06 ms, p95 9.65 ms, 100% queries with hits

life benchmark (1000 humans × 720 hourly ticks = 720000 evaluations)
  per human-tick: 676 ns
  server ticker at 2 s for all humans: 0.68 ms/tick ≈ 0.0338% of one core
  in-memory state: ~328 KiB (Rust structs, excluding shared strings)
  transitions observed: 510000
  deterministic: yes

voice benchmark (20 turns, stt mock, tts mock, simulated stt 250 ms / tts 120 ms)
  time to first audio: p50 401.0 ms, p95 405.5 ms, max 453.4 ms
  stages p50: stt 263.1 ms · reply 4.4 ms · first tts chunk 132.3 ms · total 401.0 ms
  budget (p50 < 1000 ms): pass
```

## Browser smoke test

`demo/web/` has no build step and no npm dependencies. The smoke test drives a
real Chromium-based browser (Brave, Chrome, Chromium or Edge) over the DevTools
protocol using Node's built-in WebSocket:

```sh
cargo build -p pn-cli
node scripts/browser-smoke.mjs
# or choose a browser:
PERSONOID_BROWSER="C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe" node scripts/browser-smoke.mjs
```

It starts `personoid init` + `personoid serve` on a temporary workspace and a
fresh browser profile, then checks:

1. humans, peers and the live WebSocket stream render;
2. selecting Lea renders the profile inspector;
3. sending a message renders the user bubble and the paced reply;
4. the memory inspector shows the new episode;
5. the usage inspector counts the turn;
6. time controls advance the simulated clock;
7. no page exceptions or console errors occurred.

Verified locally against Brave headless. CI runs the same script on Linux with
Chrome.
