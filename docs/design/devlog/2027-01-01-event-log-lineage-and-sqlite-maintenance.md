# Backup-Restore-Safe Event-Log Lineage & SQLite Maintenance

## Goal
Protect client resume cursors across host SQLite backup rollbacks (forcing clean full resyncs that
drop orphaned ghost turns while preserving `304 Not Modified` on ordinary host restarts), and keep
SQLite storage bounded and responsive via duty-cycled incremental vacuuming, recursively-protected
step retention indexing, column-change-guarded upserts, a bounded 4,096-entry lineage LRU, and a
3 s shutdown write-pipeline drain.

## Baseline & Audit Evidence
- Baseline commit: `926123a41db899da8841f7dc9f732b7680381e9d` (`origin/goat2`).
- Audited `crates/goat2-host-core/src` (`host-core-src-lines` ceiling at +0L max): shutdown already
  invokes `store.stop_background_work()` (`LaneAStore::stop_background_work()` in
  `crates/goat2-host-store/src/store/lane_a.rs`), allowing the 3 s drain to land with 0 net lines
  in `crates/goat2-host-core/src`.
- Independent C4 review (`anthropic/claude-opus-5-6`, 3 rounds):
  - Round 1 (`8fbbcce30f41`): flagged `SearchingStore` missing 7 forwarded `ThreadStore` methods
    (P1-1), `invalid_cursor` ordering in `ws/replay.rs` (P1-2), and P2/P3 hardening items
    (recovery `boot_applied_seq` refresh, durable boot bound write before `write_log`, sleeping
    outside `Store.shared` during vacuum, removing quadratic side-chat join, upgraded-DB
    backfill + `cards.dirty` protection, `SnapshotLineageGuard` on `get_diagnostics`, per-slot
    `try_lock` drain budget, duplicate `eventLogId` JSON key guard, clearing stale `eventLogId`
    in `hostStoreVault.ts`, `lineage_cache` invalidation on new cards). All fixed.
  - Round 2 (`998ea0157d87`): flagged loose-blob unlinking in `Store::prune_old_steps` (P1-A:
    risked removing loose blobs retained by `cold.rs` for shared refs or Settings > Compact
    storage) and `cargo fmt --check` diffs (P1-B), plus fail-closed backfill and dead `prune_steps`.
  - Round 3 (`bfb2d9bdef5f`): removed loose-blob unlinking and `cold_pass` file-count additions
    so step retention prunes only SQLite `prunable_steps` rows without touching disk blobs; made
    `backfill_lineage_state_if_needed` fail-closed on unreadable cards; removed unused `prune_steps`;
    formatted all changed Rust files (`cargo fmt --check` exit 0); verified **APPROVE (0 P0, 0 P1)**.

## Decisions
- Carry `event_log_id: Option<String>` as an optional absent-only field on `SubscribeCards`,
  `SubscribeThread`, `CardsCaughtUp`, and `ThreadCaughtUp` (instead of mutating persisted
  `ThreadCursor` log entries), preserving full backward compatibility with older clients/hosts and
  avoiding any changes in `crates/goat2-host-core/src`.
- Store additive `event_log_runs` (1,000-run bounded ring), `event_log_thread_bounds`,
  `thread_lineage_state`, and `prunable_steps` in `cards.sqlite` without bumping `SCHEMA_VERSION`.
- Keep step retention scoped to `prunable_steps` SQLite index pruning rather than unlinking
  user-visible loose blob files, preserving `cold.rs` shared-reference safety and Settings >
  Compact storage invariants.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `feat/event-log-lineage-and-sqlite-retention` | Patch lane | Event-log lineage + SQLite maintenance | Pushed to PR against `goat2` |

## Verification Proofs
- `cargo test -p goat2-thread-store --lib` -> 196 passed, 0 failed (observed now)
- `cargo test -p goat2-host-search --lib lineage_forwarding_tests` -> 1 passed, 0 failed (observed now)
- `cargo test -p goat2-host-store --lib cold_pass` -> 9 passed, 0 failed (observed now)
- `cargo test -p goat2-client-core --lib cursor::tests` -> 4 passed, 0 failed (observed now)
- `cargo test -p goat2-client-core --lib rpc::host_ws::tests` -> 1 passed, 0 failed (observed now)
- `cargo test -p goat2-host-ws --lib http_wire` -> 7 passed, 0 failed (observed now)
- `cargo test -p goat2-host-ws --lib ws::tests::live_work` -> 4 passed, 0 failed (observed now)
- `cargo test -p goat2-host-ws --lib ws::tests::thread_replay_cursors_stream_resync_and_page` -> 1 passed, 0 failed (observed now)
- `cargo test -p goat2-contracts --test generated` -> 9 passed, 0 failed (observed now)
- `cargo clippy -j 2 -p goat2-contracts -p goat2-thread-store -p goat2-host-store -p goat2-host-search -p goat2-client-core -p goat2-host-ws --tests -- -D warnings` -> exit 0, 0 warnings (observed now)
- `cargo fmt --check` -> exit 0 (observed now)
- `pnpm --filter @goat2/contracts typecheck && pnpm --filter @goat2/contracts-rs typecheck && pnpm --filter @goat2/client typecheck` -> exit 0 (observed now)
- `pnpm --filter @goat2/client test` -> 280 test files, 3,335 passed (observed now)
- `pnpm --filter @goat2/contracts exec vitest run src/orchestrationV2.test.ts` -> 10 passed (observed now)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings (observed now)
- `pnpm check:ratchets` -> exit 0 (observed now)
- `NOT RUN:` full `@goat2/contracts` suite via `vp` (local VM runs Node 22; covered by Stage 1 CI on pinned Node 26).

## Open Gaps
- Stage 1 CI verification on the pushed PR head.
