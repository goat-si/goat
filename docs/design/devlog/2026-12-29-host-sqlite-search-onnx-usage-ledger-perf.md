# Host SQLite, Search Indexer, ONNX Memory Embedder & Usage Ledger Perf

## Goal

Eliminate idle CPU wakeups, idle ONNX embed-worker RSS retention, and avoidable SQLite startup/write/reopen overhead across the host search, memory, and usage-ledger subsystems without regressing correctness, crash/symlink safety, or upgrade compatibility:

1. **ONNX `--memory-embed-worker` idle RAM:** Stop eager boot prewarm before checking vector freshness, avoid immediate worker respawn after a clean age/RSS self-recycle, tighten idle unload and RSS ceilings (with env override), and remove a duplicate status watcher task.
2. **`search-indexer` idle wakeups:** Replace the fixed `200ms` (`5.0 wakeups/s`) polling loop with an event-driven `Mutex` + `Condvar` queue that parks at `0 wakeups/s` when idle while waking immediately on writes, retries, and external FTS merge scheduling.
3. **SQLite query, index, WAL, and connection efficiency:** Remove startup full-table scans on `search.sqlite` and `usage-ledger-cursor.sqlite3`, cache the derived `UnifiedBotNotesStore` connection safely across external replacement/symlink swaps, eliminate N+1 `sync_ops` scans in `goat2-memory`, skip no-op idle writes in `usage_ledger`, and switch hot statements to `prepare_cached`.

## Baseline & Audit Evidence

- **Baseline:** `origin/goat2` at `d3a821103c17ffdd03059c1f3cab91d1432fbe56` (2026-12-29).
- **Reported nightly audit measurements (reported by origin coordinator, 2026-12-29):**
  - `--memory-embed-worker` sat idle at ~705 MiB RSS on a macOS host and 270–338 MiB idle (563 MiB HWM) on a Linux host with 0% CPU.
  - `search-indexer` woke on exact `200ms` fixed timers (`5.0 wakeups/s` while idle).
  - `search.sqlite` grew to 580 MB and `usage-ledger-cursor.sqlite3` grew to 187 MB.
- **Code audit findings (inferred from reading `d3a821103c`):**
  1. `crates/goat2-host-memory/src/memory/service/background.rs:536-545` + `service/semantic.rs:138-156`: `start_background()` unconditionally invoked `spawn_prewarm_and_sync_vectors()`, which called `mm.prewarm()` (spawning `--memory-embed-worker` and loading ONNX+tokenizer) *before* checking whether vectors were already up to date.
  2. `crates/goat2-host-memory/src/memory/service/semantic.rs:248-297`: trailing `maybe_schedule_background_prewarm()` in `search_hybrid`/`search_hybrid_batch` unconditionally respawned a fresh worker immediately after a clean `max_age` or `max_rss_bytes` self-recycle flipped `BekkoModelManager` back to `ReadyUnloaded`.
  3. `crates/goat2-host-memory/src/memory/embed_helper.rs:30,138` + `embed_worker.rs:41`: `HELPER_IDLE_UNLOAD = 120s`, `worker_idle_exit = 240s`, and `DEFAULT_WORKER_MAX_RSS_BYTES = 512 MiB` sat above typical steady-state footprints (270–338 MiB Linux RSS / ~200–340 MiB macOS `ri_phys_footprint` while `ps` RSS climbed above 500–700 MiB).
  4. `crates/goat2-host-memory/src/memory/service/background.rs:505-534`: two duplicate tasks subscribed to `model_manager.watch_status()` and both called `mark_status_dirty()`.
  5. `crates/goat2-host-search/src/search/wrapper.rs:36,351-365`: `INDEXER_TICK = 200ms` clamped `queue.recv_timeout(wait)` unconditionally even when the queue, `missed`, `retries`, and all four `merge_pending` flags were empty/false.
  6. `crates/goat2-host-search/src/search/sqlite.rs:208-216`: `merge_step` re-armed `merge_pending = true` on *any* non-`Ok(false)` result, risking an infinite wake loop on permanent SQLite errors.
  7. `crates/goat2-host-search/src/search/mod.rs`: `clear_pair_text_batch` ran an unindexed table scan over `messages` (`WHERE cjk_bigrams IS NOT NULL AND cjk_bigrams <> ''`) on every startup, and hot write/query/backfill/document-queue paths called `prepare()` per statement.
  8. `crates/goat2-host-memory/src/memory/bot_notes.rs`: `UnifiedBotNotesStore` opened and closed a fresh SQLite connection (8 PRAGMAs + DDL) on every read/write/search call.
  9. `crates/goat2-memory/src/sync_db/maintenance.rs`: `status_snapshot()` ran an N+1 full scan of `sync_ops` per peer; `index.rs` and `sync_db/state.rs` lacked `journal_size_limit`/`mmap_size = 0` bounds and used uncached `prepare()`.
  10. `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db.rs`: `load_store()` executed `(SELECT COUNT(*) FROM events e WHERE e.cursor_id = c.id)` across the entire `WITHOUT ROWID` `events` table on every open even though callers only check `stored_events > 0`; `write_cursor_with_rollup()` reloaded all stored events on pure appends; unchanged idle scans still bumped `meta.generation`, ran hygiene, and rewrote `cached_wire_snapshot`.

## Decisions

1. **Lazy startup vector sync & no immediate post-recycle respawn (`goat2-host-memory`):**
   - Added `spawn_startup_vector_sync()` which invokes `sync_vectors_in_background()` directly; `vector_build::build_pass()` already calls `mm.prewarm()` only when `!missing.is_empty()`.
   - Gated trailing `maybe_schedule_background_prewarm()` in `search_hybrid` and `search_hybrid_batch` on `if !embedded` so a clean self-recycle leaves the worker unloaded until the next semantic demand.
   - Tightened defaults to `HELPER_IDLE_UNLOAD = 60s` (overridable via `GOAT2_MEMORY_EMBED_IDLE_SECS`), `worker_idle_exit = idle_unload * 2` (`DEFAULT_WORKER_IDLE_EXIT = 120s`), and `DEFAULT_WORKER_MAX_RSS_BYTES = 384 MiB`.
   - Removed the duplicate `watch_status()` subscriber task.
2. **Unified `Mutex<QueueState> + Condvar` `IndexerQueue` (`goat2-host-search`):**
   - Replaced `mpsc::sync_channel` + separate `Shared::missed` mutex + `200ms` tick with a single `IndexerQueue` so capacity overflow (`missed`), `stop`, `closed`, and `merge_epoch` notifications are race-free.
   - Parks indefinitely in `Condvar::wait_while` when idle (`0 wakeups/s`); arms `IDLE_MERGE_DELAY` (`200ms`) only while `SearchIndex::has_merge_pending()` is true; `SearchIndex::schedule_merges()` wakes a parked indexer via a `Weak<IndexerQueue>` hook without extending its lifetime.
   - `CloseHandoff::drop` sets `closed = true`, clears `jobs`/`missed`, and completes outstanding handoff tickets so `after_queued_writes` and `wait_indexed` cannot deadlock on early exit or panic.
   - `merge_step()` only re-arms `merge_pending` on `Ok(true)` or transient SQLite errors (`OperationInterrupted`, `DatabaseBusy`, `DatabaseLocked`).
3. **Partial covering index placed after schema column migration (`goat2-host-search`):**
   - Created `messages_legacy_pair_text ON messages (rowid) WHERE cjk_bigrams IS NOT NULL AND cjk_bigrams <> ''` in `LEGACY_PAIR_TEXT_INDEX_SQL`, executed *after* `match version.as_deref()` (post-`ensure_cjk_bigrams_column`) so legacy schema `5`/`7` DBs upgrade in place rather than failing `SCHEMA` (caught during C-Gate Round 1).
4. **Inode-tracked cached SQLite connection (`goat2-host-memory` `bot_notes`):**
   - Cached `CachedIndexConn { conn, file_id }` inside `UnifiedBotNotesStore` and checked `symlink_metadata` + `(dev, ino)` (on Unix) before reuse in `with_index_conn_locked`, `maintain`, and `remove_bot_index`.
   - Added retry-once recovery on `SQLITE_READONLY_DBMOVED` and symlink-checked corruption recovery via `open_index_db()` (caught during C-Gate Round 1).
5. **SQLite WAL/query/append-fast-path improvements (`goat2-memory` & `usage_ledger`):**
   - Set `journal_size_limit = 64 MiB`, `mmap_size = 0`, and `temp_store = MEMORY` on memory/bot-notes DBs; batched `count_pending_ops_batch` in `goat2-memory/src/sync_db/maintenance.rs`.
   - In `usage_ledger`: replaced `COUNT(*)` with `EXISTS` in `load_store()`; added `CursorSlot::{loaded_len, loaded_last_seq, prefix_dirty}` for an O(delta) append-only fast path in `write_cursor_with_rollup()`; skipped `meta.generation` bumps and post-scan hygiene on unchanged idle scans while tracking `needs_legacy_auto_vacuum_check` so legacy `auto_vacuum = NONE` DBs still convert on their first scan; set `PRAGMA wal_autocheckpoint = 1000` and raised `POST_PRUNE_RECLAIM_STEPS` to `64`; tracked `wire_cache_dirty` in `service.rs` so unchanged periodic refreshes skip redundant `cached_wire_snapshot` writes while pre-scan pricing invalidations and failed saves always re-persist before publishing `has_scanned` (refined during C-Gate Round 1).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/96d66778` | C3 perf audit & patch lane | `crates/goat2-host-search/`, `crates/goat2-host-memory/`, `crates/goat2-memory/`, `crates/goat2-host-engines/src/providers/usage_ledger/`, `docs/design/devlog/` (`crates/goat2-host-core/src` `+0L`) | Rebased linearly onto `origin/goat2` `2123945b075` (Train #4; ported split submodules `ledger_db/{cursors,lifecycle,scan}.rs` and `search/{mod,schema,maintenance,indexing}.rs`), replacing pre-rebase tip `a307c5bb31` (2026-12-29) |

## Verification Proofs

All checks below ran fresh after rebasing onto `origin/goat2` (`2123945b075ace082fb868b45d768a415a0eab23`) (observed now):

- `cargo test -p goat2-host-memory` -> **PASS** (`476 passed; 0 failed; 1 ignored`, including new tests `helper_idle_unload_env_parses_positive_override_and_defaults_to_60s`, `startup_background_with_up_to_date_vectors_spawns_zero_embed_workers`, `clean_recycle_during_search_does_not_immediately_respawn_worker`, `cached_index_connection_recovers_after_external_file_replacement`, `cached_index_connection_refuses_external_symlink_replacement`).
- `cargo test -p goat2-host-search` -> **PASS** (`169 passed; 0 failed; 2 ignored`, including new tests `search_indexer_parks_with_zero_wakeups_when_idle_and_wakes_on_write_and_merge`, `legacy_pair_text_scan_uses_partial_covering_index`, `schema_7_without_cjk_bigrams_column_upgrades_in_place_with_partial_index`).
- `cargo test -p goat2-memory` -> **PASS** (`116 lib + 104 integration passed; 0 failed`).
- `cargo test -p goat2-host-engines --lib providers::usage_ledger` -> **PASS** (`130 passed; 0 failed`, including new tests `idle_unchanged_scan_writes_zero_sqlite_rows_and_append_fast_path_matches_memory`, `prescan_pricing_invalidation_after_hydration_still_repersists_wire_snapshot`).
- `cargo clippy --all-targets -p goat2-memory -p goat2-host-search -p goat2-host-memory -p goat2-host-engines -- -D warnings` -> **PASS** (`0 warnings`).
- `cargo fmt --check` -> **PASS** (`0 diffs`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> **PASS** (`discipline: 0 finding(s)`).
- `pnpm check:parity` -> **PASS** (`surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 66 with shared golden vectors; 0 finding(s)`).
- `git diff --stat origin/goat2 HEAD -- crates/goat2-host-core/src` -> **PASS** (`+0L`).
- Independent Code C-Gate review:
  - Round 1 (`2b3243aea3`): **BLOCK** (2 P1 + 2 P2).
  - Round 2 (`20291d879b`): **PASS** (0 P0, 0 P1, 0 P2; 2 non-blocking P3 notes recorded below).

`NOT RUN: full cargo test --workspace (scoped to the 4 modified Rust crates), frontend/desktop/mobile builds & Playwright/simulator E2E (no UI/TS/mobile files changed), live multi-hour macOS/Linux RSS/wakeup soak measurements post-patch.`

## Open Gaps

1. **[Out of scope — separate lane]** `goat2-cards-for` (`crates/goat2-host-ports/`) also appeared in the 200ms wakeup audit and lies outside this lane's exclusive write scope.
2. **[P3 — fix-forward]** `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db/scan.rs`: `db_mutated` does not count the once-per-cooldown `META_ROLLUP_LAST_PRUNED_AT` write when `prune_old_raw_events` deletes 0 rows.
3. **[P3 — fix-forward]** `crates/goat2-host-engines/src/providers/usage_ledger/service.rs`: `set_pricing_overrides` / `refresh_pricing_with` set `wire_cache_dirty = true` without taking `publish_lock`, leaving a narrow cold-boot race window if invoked concurrently inside `hydrate_persisted_if_cold()`.
