# Host SQLite size, retention and WAL hygiene

## Goal
Every SQLite file the host writes stays bounded: a WAL that is cut back after checkpoints, freed
pages that go back to the file system, and retention on tables that only grow. No active user state
is deleted.

## Baseline & Audit Evidence
Baseline: `goat2` at `63f13bd1` (2026-12-18).

Reported by the owner (macOS host data folder): `search.sqlite` 322 MB (WAL 1.0 MB),
`usage-ledger-cursor.sqlite3` 125 MB, `hub-transfer.sqlite` 26 MB, `code_cell_journals.sqlite`
12 MB with a 4.0 MB WAL, `cards.sqlite` 13 MB with a 1.1 MB WAL.

Observed on a Linux test host one day old (read-only copies): `hub-transfer.sqlite` 20.7 MB with
`auto_vacuum = 0`, one `streams` row (slot `replica`, a 20.5 MB complete archive) and 1 free page;
`proactive-activity.sqlite` created by this build with `auto_vacuum = 0`;
`usage-ledger-cursor.sqlite3` with `auto_vacuum = 0`.

Observed (sqlite 3.45, scratch database with the search schema, 14.0 MB of message text): the
file is 47.8 MB, 3.4 times the text (`message_search_data` 25.2 MB, `messages` 16.9 MB).

### Audit table (every SQLite file opened read-write under `crates/`)

| File | Code | Found | Change |
|---|---|---|---|
| `search.sqlite` | `crates/goat2-host-search/src/search/mod.rs`, `sqlite.rs` | Incremental for new files; older files up to 256 MiB migrate once in the background, larger ones are marked `skipped_size`. Incremental vacuum and PASSIVE/TRUNCATE checkpoints every 128 writes, FTS merges, manual compaction. No `journal_size_limit`. Deleted threads are removed at catch-up. Size is content: every finished user and assistant message of every thread, trigram FTS about 3.4 times the text, so 322 MB is about 95 MB of message text. | `journal_size_limit` 64 MiB on both connections. |
| `usage-ledger-cursor.sqlite3` | `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db.rs` | WAL with `auto_vacuum = NONE`, no `journal_size_limit`, no checkpoint or vacuum. Holds every parsed usage event of every provider log still on disk (`events` plus two indexes), one more row per dedup key in `rollup_resolved_keys` and 30-minute session rollups. Deleted logs are already bounded (256 archived cursors, then folded rollups, `archive.rs`). Scans delete and rewrite event rows and a pricing change rebuilds every rollup in one transaction, so the file and WAL keep their high-water mark. | New files start incremental. After the next committed scan an older file converts with one VACUUM (files up to 512 MiB; a non-busy failure is recorded in `meta` and not retried). `journal_size_limit` 64 MiB. After every scan: bounded freelist reclaim and an idle WAL truncate. No event is pruned: events are the history behind all-time totals. |
| `hub-transfer.sqlite` | `crates/goat2-host-bot/src/bot/auto_hub/transfer/store.rs` | Rollback journal, `auto_vacuum = NONE`. One row per slot and five fixed slots (`sender`, `replica`, `adoption`, `verified`, `installation`), each at most 128 MiB, file capped at 1 GiB by `max_page_count`. The size is the live hub copy kept for failover and block reuse. Pages freed by a smaller revision stayed in the file. | New files start incremental. An older file converts once per process (whole spool size). At open and after every `start` / `save` the freelist above the shared budget is returned, recomputing the budget after each shrink (at most 8 passes). Slots are not pruned: each is live protocol state. |
| `code_cell_journals.sqlite` | `crates/goat2-host-screen/src/screen/journal.rs`, `journal/steps.rs` | WAL, incremental for new files, `journal_size_limit` 64 MiB, TTL 24 h, 256 lineages, KV caps. Never ran `incremental_vacuum` or a TRUNCATE checkpoint, so freed pages and the WAL stayed. Expired lineages were deleted only when a new lineage started. | Open does no optional work. After fence and delete-receipt reconciliation the host starts `background_upkeep` on its own thread: expired lineages (past TTL and approval grace, unpinned) are deleted 16 per lock hold, an older file up to 16 MiB converts with one VACUUM, then a bounded reclaim and idle WAL truncate, all with busy timeout 0. The lineage cap stays an admission rule. Bounded reclaim and idle WAL truncate also follow a lineage deletion at admission and a live purge that deleted rows; the purges of startup fence reconciliation leave that to the upkeep. An eviction whose delete fails or removes nothing now stops instead of retrying the same victim, and a failed expiry delete is logged. |
| `proactive-activity.sqlite` | `crates/goat2-host-bot/src/bot/proactive/store.rs` | `auto_vacuum = INCREMENTAL` was set after `journal_mode = WAL`, which SQLite ignores, so every file was `NONE`. No `journal_size_limit`. Audit log capped at 200 rows; the other tables are small, per-firing rows. | `auto_vacuum` asked for before WAL, `journal_size_limit` 64 MiB, older files up to 16 MiB convert in a one-time upkeep the background loop runs on a blocking worker (the store is opened for every action, so open does none of it), bounded reclaim after the audit prune. |
| `cards.sqlite` | `crates/goat2-thread-store/src/index.rs` | Incremental, 64 MiB limit, bounded reclaim and idle batches. One row per thread. | None. |
| `mcp-keys.sqlite`, `scheduled-tasks.sqlite`, `gateway.sqlite`, `external_mailboxes.sqlite`, `artifacts.sqlite`, memory `fts.sqlite` / `sync.sqlite` / `external.sqlite` / `bot_notes.sqlite`, `channels/{slack,telegram,discord}/state.sqlite` | `goat2-host-ports`, `goat2-host-gateway`, `goat2-host-mcp`, `goat2-host-store`, `goat2-memory`, `goat2-host-memory`, `goat2-host-channels` | Incremental, `journal_size_limit`, bounded vacuum and checkpoints already in place. | None. |
| `site_notes.sqlite` | `crates/goat2-host-screen/src/screen/site_notes.rs` | WAL, `NONE`, no limit. User-written notes per site, a few KiB. | None (no growth path). |
| `live-actions.sqlite` | `crates/goat2-host-mcp-dispatch/src/live_actions/receipts.rs` | Rollback journal, `sends` rows never pruned (one per live send, used for idempotent recovery). | None, see Open Gaps. |
| offline trust store | `crates/goat2-host-mesh/src/offline_trust/store.rs`, `queue.rs` | WAL, TTL pruning of queue, seen and approvals, 256-entry queue cap. | None. |
| `limit_auto_resume.sqlite` | `crates/goat2-thread-store/src/limit_auto_resume.rs` | WAL, holds deleted on resume. | None. |
| artifact KV files | `crates/goat2-host-store/src/artifacts/kv.rs` | Rollback journal, one file per artifact under its quota. | None. |
| Read-only opens | usage scanners, `goat1_import`, `worktree/other_homes.rs`, opencode usage limits | Other programs' files opened read-only. | None. |

Out of scope here (owned by other work): `remote_cards.sqlite` and `crates/goat2-client-cache/`.

## Decisions
- One shared helper, `crates/goat2-thread-store/src/sqlite_space.rs`: `prefer_incremental`
  (before WAL), `convert_to_incremental` (one VACUUM under a size cap), `truncate_wal_if_idle`
  (busy timeout 0, restored) and `maintain`. `goat2-host-engines` and `goat2-host-screen` now depend
  on `goat2-thread-store` (layer 0; already in the engines build graph, light for screen), and
  `goat2-host-search` moves it from a dev-dependency to a normal one (already reached through
  `goat2-host-store`).
- `journal_size_limit` stays at the workspace's 64 MiB.
- No conversion VACUUM runs on an open path. The usage ledger converts after a committed scan
  (scans run on a blocking worker; several open sites are synchronous), the code cell journal in an upkeep on a
  background thread started (after fence and receipt reconciliation) by `crates/goat2-host-core/src/core/host_open.rs`, the proactive store in
  the background loop's first step on a blocking worker. The hub spool converts at open because every
  spool operation already runs inside `spawn_blocking`.
- Retention: no new row pruning. The usage events, hub slots and search messages are user history
  or live state; their growth comes from content, and the archived-log cap that bounds the ledger
  already exists. Expired code cell lineages are deleted by the background upkeep because the
  existing TTL rules already treat them as gone; the upkeep never evicts by the lineage cap.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this pull request's branch | host SQLite hygiene | this entry | see the pull request |

## Verification Proofs
Fail-first (new tests on the unfixed stores, helper present but unused), 2026-12-18:
- `cargo test -p goat2-host-engines --lib -- a_new_ledger_database a_legacy_ledger_database a_scan_that_frees`: 3 failed.
- `cargo test -p goat2-host-bot --lib -- a_new_spool a_legacy_spool a_new_proactive a_legacy_proactive`: 4 failed.
- `cargo test -p goat2-host-screen --lib -- expired_lineages_are_swept purging_a_deleted_thread a_legacy_journal`: 3 failed.
- `cargo test -p goat2-host-search --lib -- the_search_index_bounds_its_wal`: 1 failed.
- `cargo test -p goat2-thread-store --lib sqlite_space`: 11 passed.

After the fix: see the pull request for the focused suites, clippy, fmt, layer check and
`git diff --check`.

## Open Gaps
1. `search.sqlite` above 256 MiB that was never migrated keeps `auto_vacuum = NONE`; its size is
   mostly indexed text. Shrinking it needs a product decision (cap indexed text per message, or
   leave archived threads out of the index). Next step: measure `dbstat` on a large real index.
2. `usage-ledger-cursor.sqlite3` keeps each dedup-keyed event twice (`events` and
   `rollup_resolved_keys`). Next step: measure the split on a large real ledger before changing the
   rollup schema.
3. `live-actions.sqlite` `sends` is never pruned. Low volume; needs the point after which a send's
   receipt is no longer needed for recovery.
4. Proactive briefings, drafts, dedup ledger, completed firings, daily budgets and cooldowns are not
   pruned (small rows, one set per firing).
