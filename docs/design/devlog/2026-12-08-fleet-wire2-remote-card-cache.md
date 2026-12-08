# Fleet wire 2 remote card cache

Base: `c8001b1a3aeb3a3d91f62e31970444ba5b2e565c`; implementation: `b7bfa8f765`.

The hub opens `remote_cards.sqlite` at server startup, hydrates detached projections with a fresh hub generation and their source cursor, and falls back to an in-memory hub with a warning if the cache cannot open. `crates/goat2-mesh` queues source-numbered snapshots and accepted deltas; the host-mesh writer owns SQLite on one thread, drains queued operations, records names even on empty snapshots, and invalidates a machine on a stale or incompatible delta. Explicit removal purges; host and Pen session shutdown preserve the cache. A Pen snapshot reconciles persisted bindings only after membership has actually been reported, including bindings whose projections were evicted from memory.

Verification on the implementation:

- `cargo test --locked -p goat2-mesh -p goat2-thread-store -p goat2-host-mesh --lib --quiet`: 174, 71 and 172 passed; one existing host-mesh Pen E2E ignored because `GOAT2_PEN_E2E_BIN` is not configured.
- `cargo test --locked -p goat2-host-core --lib shutdown_tests`: 7 passed (1,357 filtered).
- `cargo test --locked -p goat2-host --test remote_thread_view remote_cards_survive_hub_restart_and_resume_without_reset`: one passed; the completed card survives the hub restart, the saved source cursor is sent and no reset is observed through catch-up.
- `cargo clippy --locked -p goat2-mesh -p goat2-thread-store -p goat2-host-mesh -p goat2-host-core -p goat2-host --all-targets -- -D warnings`: passed.
- `cargo fmt --check`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts c8001b1a3aeb3a3d91f62e31970444ba5b2e565c HEAD`, and `pnpm check:ratchets`: passed.
- `pnpm --filter @goat2/web exec vitest run --project unit src/v1/seam/__tests__/seamContracts.test.ts`: 4 passed. `cargo test --locked -p goat2-host-device --lib device::seam_tests`: 10 passed.
- `cargo test --locked -p goat2-host --test seam_contracts`: 4 passed, with Go build scratch in the lane cache and removed after the run.
- Disk preflight passed with 910 GB free; no `.dSYM` directories under `target/debug/deps`. The lane target was 17 GB by `du`, above the 15 GB lane budget; the owner was informed and no lane files were deleted.

NOT RUN: full host-core library suite; the ignored real-Pen E2E; cross-platform post-merge host run; independent C4 review (requested from the parent).
