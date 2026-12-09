# Memory v2 forget purge, idle compaction and Pool readiness (Part 10)

## Goal
A forgotten memory leaves no readable copy anywhere under the memory folder, the periodic
maintenance does no work while memory is idle, and the readiness of the bot Pool (DS-16,
GOAT2_POOL) is written down with what still blocks promotion.

## Baseline & Audit Evidence
Baseline: origin/goat2 at bd821c24626 (2026-12-10).

- Forget purge (read): crates/goat2-memory/src/forget.rs (purge_files_and_history_with_bot_scope)
  already scrubs Markdown pages, page families, bot files, conflicts, episodic .md/.jsonl shards,
  per-page .history, .history/runs.jsonl, unACKed sync ops and the inbox. The FTS rows and vector
  entries are removed (store_remember.rs execute_forget_scoped); recall receipts are scrubbed in
  goat2-host-memory receipts.rs. Vector metadata holds no text.
- Observed now, red: a new test scanning every file under the memory root after a forget
  (tests/forget_purge.rs forget_leaves_no_forgotten_bytes_anywhere_on_disk) found the forgotten
  text in .index/fts.sqlite-wal and .sync/sync.sqlite-wal (old page images survive until the WAL
  is truncated), and, after the WAL fix, in .index/fts.sqlite itself: plain FTS5 deletes keep the
  old trigram segments (with positions, enough to rebuild the text) until a merge.
- Consolidation (read): the dream scheduler (goat2-host-memory dream/scheduler.rs) ticks hourly
  and stops at the auto gate unless sessions are pending; entries per run are capped
  (max_entries_per_run) and resumable from a cursor. The 60 s maintenance loop
  (service/background.rs) ran gc_and_compact on every tick even when idle: it read and parsed every
  .history/*.jsonl file (history.rs trim_all_history_with_global_cap), vacuumed and checkpointed
  both databases, walked the budget and then sent a status update.
- Pool (read): docs/lanes/goat2_bot_redesign.md section GOAT2_POOL=1 records blocker 1 done (brain
  fence) and blocker 2 open (Step 4: replicate the main bot's conversation and memory for live
  stand-in replies; UI callers for PoolPrimarySet and failover_notice). The code is in
  crates/goat2-host-core/src/bot/pool*.rs, out of this lane's scope.

## Decisions
- After every forget, fold both SQLite WALs into their main files and truncate them
  (secure_delete already zeroes freed pages there). Only the store opens these files, so the
  TRUNCATE checkpoint has no reader to wait for.
- Turn on FTS5 secure-delete for docs_fts (persisted in the table config). The first open of an
  index written before it runs the FTS5 rebuild command, so segments of rows deleted earlier are
  dropped (the secure_delete pragma zeroes their pages), then truncates its WAL.
- The WAL purge after a forget is checked: a reader holding the log or an I/O error leaves it
  pending (MemoryStore::pending_wal_purge). The forget itself is still applied, so synced forgets
  never fail; the host forget runs its receipt scrub, ACK tracking and sync trigger, then returns
  the WalPurgeIncomplete error; compact_if_needed treats a pending purge as due and retries it.
  (C-gate round 1 P1s, gpt-6.1-terra xhigh.)
- The purge obligation is durable: .index/wal-purge-pending is written before a forget's purge
  and before the secure-delete migration (whose flag and rebuild commit in one transaction), and
  removed only after both checked truncates succeed. Store open loads it and retries, so a crash,
  restart or busy reader never drops it. An index file that exists but cannot be opened is
  removed by a forget (no delete can reach it; it is rebuildable). (C-gate round 2 P1s; no third
  round per the two-round rule, each fix proven by a red test.)
- The outgoing Forget op still carries the sentence: the frozen v1 MemoryForgetTarget wire
  contract needs it so peers can purge, and the op leaves the journal once peers ACK it. Changing
  that is a contracts change (open gap 1); the test allows exactly that copy.
- MemoryStore::compact_if_needed(ts_ms) (crates/goat2-memory/src/compaction.rs) compacts only
  when a cheap fingerprint changed (sync connection total_changes, FTS write count, stat-only
  signature of .history/), an inbox op passed its TTL, or one idle hour passed (the time-based
  peer live window GC). The host loop calls it and sends a status update only when it ran.
  Explicit memory compaction still always runs.
- Pool: no change; promotion needs the Step 4 product work above.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part10_memory_v2 | Part 10 lane | forget WAL/FTS purge, idle compaction | see PR |

## Verification Proofs
- Red first: forget_leaves_no_forgotten_bytes_anywhere_on_disk fails with each fix reverted alone
  (WAL leak without the checkpoint, fts.sqlite trigram leak without secure-delete); passes with
  both.
- forget_purge.rs opening_a_legacy_index_drops_trigrams_of_rows_deleted_before_secure_delete
  fails without the rebuild step; forget_blocked_by_a_wal_reader_is_reported_and_purged_by_maintenance
  holds a read transaction on the index during the forget and across a store restart;
  legacy_migration_blocked_by_a_reader_stays_pending_until_purged and
  forget_removes_an_index_that_cannot_be_opened. Each fails with its fix disabled (marker resume
  removed; unopenable index kept).
- tests/compaction_idle.rs: idle ticks skip, any write or outside history change wakes it, the
  idle sweep runs at exactly one hour, an expired inbox op is pruned before the sweep. Explicit
  timestamps, no sleeps.
- cargo test -p goat2-memory, cargo test -p goat2-host-memory, clippy -D warnings, fmt, ratchets,
  v1-lift check and discipline check: results in the PR description.

## Open Gaps
1. Forget op plaintext in the sync journal until peers ACK: needs MemoryForgetTarget to carry
   salted shingle hashes (contracts and peer protocol version).
2. The maintenance loop still wakes once a minute for an in-memory check; a write-driven wakeup
   would make it zero when idle.
3. Pool promotion: Step 4 replication and the PoolPrimarySet / failover_notice UI callers.
