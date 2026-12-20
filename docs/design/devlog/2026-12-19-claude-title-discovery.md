# Claude title regeneration after model discovery

## Goal and audit

On frozen goat2 `262794c8b540d41b7e98e7ab45db5ce9149c32c6`, CI run 50511202198 job 155855698479 reported a failed title at `crates/goat2-host/tests/thread_title.rs:1242`. The unmodified Linux fixture passed alone and with all 22 tests. To isolate the ordering, I observed provider publication after the first run, then regenerated the title.

The test introduced in `0619e68c2e04` pins a dated alias of the model at `crates/goat2-engine-claude/data/model-manifest.claudeAgent.json:895-900`. Before publication, `crates/goat2-host-ports/src/core/git_text_context.rs:32-42` accepts a startable pin. With a populated catalog, `crates/goat2-host-worktree/src/text_generation_route.rs:91-114,213-225` matches the exact slug and otherwise tries a fallback. Completed turns can trigger provider discovery through memory extraction (`crates/goat2-host-core/src/core/actor/finish.rs:584-591`, `crates/goat2-host-memory/src/memory/extract/llm.rs:395`, added refresh in #6061).

In five Linux runs, the provider list appeared 41–47 ms after the test observed the answered thread without requesting a refresh. Temporary title-only tracing showed unsupported text generation. The fake Codex engine recorded one title call in each failing run and zero before discovery. Its unscripted response is `Unsupported` at `crates/goat2-host-engines/src/engine/fake/factory.rs:82-90`. The CI assertion alone cannot identify the internal error on that runner.

## Fix and verification

On `fix/claude-title-probe`, require a published Claude catalog and use its canonical slug. Keep production routing, deadlines and the assertions on outcome, title and source unchanged.

- `cargo test --locked -p goat2-host --test thread_title host_title_regeneration_works_with_non_codex_engine_claude -- --exact` failed with the reported outcome on `5f27967406d623126bd5aea6f403839fdbeaecaf` and passed on `3c8f378a3f9d0005b136a05b5eda63e2d1ef674c` after the slug change.
- `cargo test --locked -p goat2-host --test thread_title` passed all 22 tests on the fixed source. The independent review found no P0/P1 issues.
- The isolated test passed 50/50 serial runs under CPU load with `RUST_TEST_THREADS=4` and 40/40 parallel repetitions without added load.
- NOT RUN: full CI, native suites and live providers, outside this Linux fixture investigation.
