# Backup-Restore-Safe Event-Log Lineage & SQLite Maintenance

## Goal
Protect client resume cursors across host SQLite backup rollbacks (forcing clean full resyncs that
drop orphaned ghost turns while preserving `304 Not Modified` on ordinary host restarts), and keep
SQLite storage bounded and responsive via duty-cycled incremental vacuuming, recursively-protected
step retention, column-change-guarded upserts, a bounded 4,096-entry lineage LRU, and a 3 s shutdown
write-pipeline drain.

## Baseline & Audit Evidence
- Baseline commit: `926123a41db899da8841f7dc9f732b7680381e9d` (`origin/goat2`).
- Audited `crates/goat2-host-core/src` (`host-core-src-lines` ceiling at +0L max): shutdown already
  invokes `store.stop_background_work()` (`LaneAStore::stop_background_work()` in
  `crates/goat2-host-store/src/store/lane_a.rs`), allowing the 3 s drain to land with 0 net lines
  in `crates/goat2-host-core/src`.
- Independent review (`anthropic/claude-opus-5-6`, round 1 on `8fbbcce30f41`) caught:
  - P1-1: `SearchingStore` (`crates/goat2-host-search/src/search/wrapper.rs`) did not forward the
    7 new `ThreadStore` methods. Fixed by forwarding all 7 methods and adding a forwarding test.
  - P1-2: `crates/goat2-host-ws/src/ws/replay.rs` checked `holds_thread_cursor` before
    `cursor.seq > last`, turning legacy `invalid_cursor` resets into `epoch_changed`. Fixed by
    restoring `cursor.seq > last` ahead of the lineage check.
  - P2-1..P2-7 & P3-1..P3-4: refreshed `boot_applied_seq` across startup recovery and persisted the
    thread boot bound before `write_log`; moved vacuum rest sleeps outside `self.shared`; dropped
    the redundant quadratic `WITH RECURSIVE` side-chat join; backfilled `thread_lineage_state` from
    `cards` before pruning and excluded `cards.dirty != 0`; unlinked pruned loose step blobs safely
    outside `self.shared` and tallied reclaimed bytes in `cold_pass`; attached `SnapshotLineageGuard`
    on `get_diagnostics`; enforced `drain_writes` deadline per slot with `try_lock`; guarded against
    duplicate `"eventLogId"` JSON keys; cleared stale `eventLogId` in `hostStoreVault.ts` when
    omitted; invalidated `lineage_cache` on newly appearing ancestor cards.

## Decisions
- Carry `event_log_id: Option<String>` as an optional absent-only field on `SubscribeCards`,
  `SubscribeThread`, `CardsCaughtUp`, and `ThreadCaughtUp` (instead of mutating persisted
  `ThreadCursor` log entries), preserving full backward compatibility with older clients/hosts and
  avoiding any changes in `crates/goat2-host-core/src`.
- Store additive `event_log_runs` (1,000-run bounded ring), `event_log_thread_bounds`,
  `thread_lineage_state`, and `prunable_steps` in `cards.sqlite` without bumping `SCHEMA_VERSION`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `feat/event-log-lineage-and-sqlite-retention` | Patch lane | Event-log lineage + SQLite maintenance | Updated on commit |

## Verification Proofs
- Updated after final commit and review round 2 verification.
- `NOT RUN:` full `@goat2/contracts` suite via `vp` (local host uses Node 22; covered by Stage 1 CI
  on pinned Node 26; `orchestrationV2.test.ts` and `@goat2/contracts` typecheck ran locally).

## Open Gaps
- Awaiting independent review round 2 approval and Stage 1 CI green on exact HEAD.
