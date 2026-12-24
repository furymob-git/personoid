# Demos

Interfaces used to test and showcase personoid. They are clients of the
`personoid serve` API and WebSocket events; none of them contains runtime
logic.

| Folder       | What it is                                                        |
| ------------ | ----------------------------------------------------------------- |
| `web/`       | The dependency-free web console (Discord-like messenger + inspector). Embedded in the `personoid` binary by `personoid-serve` (no build step). |

Future demos live in their own folder here, for example `voice/` for the
real-time speech playground or `discord/` for a sandbox bot. Keep the server
and API in `crates/personoid-serve` and the clients in `demo/`.

## Running the web console

```sh
cargo run -p pn-cli -- init
cargo run -p pn-cli -- serve
# open http://127.0.0.1:4242
```

The console is exercised end to end in a real browser by
`scripts/browser-smoke.mjs` (see [`docs/evals.md`](../docs/evals.md)).
