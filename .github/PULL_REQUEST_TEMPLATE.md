## What

<!-- One or two sentences. Link the issue: Closes #12 -->

## Why

<!-- The problem this solves, and alternatives you considered if relevant. -->

## Checklist

- [ ] Tests added or updated and `cargo test --workspace` is green
- [ ] `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` pass
- [ ] Docs updated (README, `docs/`, rustdoc on public API)
- [ ] `CHANGELOG.md` updated under `Unreleased`
- [ ] An ADR was added for any structural decision
- [ ] Benchmarks or numbers attached if a hot path changed (memory, prompt, life tick)
- [ ] No new dependency without justification in the description
- [ ] Demo changes keep `demo/web/` dependency-free (no build step)

## Notes for the reviewer

<!-- Anything non obvious, risks, or follow-ups. -->
