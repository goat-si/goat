# PERF-P1-02 · Usage ledger history in SQLite

Lane `goat2_r4_mem_rss_p1_02_usage_sqlite`, base `32ef773ec46`. Row PERF-P1-02 in `docs/backlog/P1.md` (the
usage-ledger half; the Bekko helper half stays a separate slice, see the end). Class C3: storage and memory lifecycle
of a host service, full review.

## Phase P · What the ledger holds today

- The ledger is not a JSONL file. `UsageLedger` (`crates/goat2-host-engines/src/providers/usage_ledger/mod.rs`)
  scans provider transcripts and keeps a `CursorStore` (`cursor.rs`): one `FileCursor` per source file with its byte
  offset, file identity, parser state and **every parsed `UsageEvent`**, plus archived cursors of deleted files and a
  folded rollup. The whole store is one JSON document, `<data_dir>/usage-ledger-cursor.json`, read fully on open and
  rewritten fully (atomic temp + rename) after every scan that changed anything.
- `53accadd75` (PERF-P0-02) drops the resident ledger after 120 s with no subscriber and trims the heap. While the
  Usage screen is open, or for 2-3 minutes after a peer `/mesh/usage` query or a pricing change, the full event set
  is resident: 128,000 events took 47 MB live (about 370 bytes each), a snapshot build added 48 MB that glibc kept,
  and each changed scan re-serialized the whole 40.6 MB cursor file.
- Snapshot building (`aggregate.rs` `build_snapshot_from_iter_inner`) runs `deduplicate_events` first, which
  collects a `Vec<Cow<UsageEvent>>` and a `HashMap` of every dedup key: O(events) on top of the store.

## Phase A · Design (round 2, after the Terra plan audit)

Round 1 (gpt-6.1-terra xhigh, REJECT, five P1s): stale legacy JSON as a recovery source and JSON fallback writes
shadowed by SQLite; scan memory still proportional to history (changed cursors held until the end, the prune step
loading every cursor, whole-file import); the prune hook missing cursors already detached from the store; generation
and commit-outcome handling; unspecified API changes (`scan_without_save`, `raw_events`, `events`). Each is answered
below.

Storage: `<cursor file stem>.sqlite3` next to the cursor file (host default `<data_dir>/usage-ledger-cursor.sqlite3`),
`rusqlite` (already a dependency of the crate), WAL, `synchronous=NORMAL`, `busy_timeout`, `temp_store=FILE`, opened
with `SQLITE_OPEN_NOFOLLOW` after a `symlink_metadata` check; created `0600` on Unix.

- `meta(key, value)`: schema version, legacy import outcome, write generation.
- `cursors(id INTEGER PRIMARY KEY, active INTEGER, file_key TEXT NULL, archived_ord INTEGER NULL, state TEXT)`:
  `state` is the existing `FileCursor` serde JSON with `events` empty, so cursor metadata round-trips exactly.
- `events(cursor_id, seq, provider, model, session_id, dedup_key, ts_secs, ts_nanos, 7 token columns, reported_cost,
  PRIMARY KEY(cursor_id, seq)) WITHOUT ROWID`, partial index `(dedup_key, provider) WHERE dedup_key IS NOT NULL`
  (serves both the provider+key snapshot grouping and the key-only compaction lookup). u64 tokens are bit-cast to
  i64 and timestamps stored as seconds + nanoseconds, so every value round-trips exactly.

One authoritative history: SQLite. The legacy `usage-ledger-cursor.json` is never written again by this build; it stays
as the frozen pre-migration snapshot.

Resident state: the `CursorStore` keeps each cursor's metadata with an empty `events` vector. A `#[serde(skip)]` slot on
`FileCursor` holds its row id, whether its events are loaded, its stored event count and a hash of its stored row.
`FileCursor::has_events()` uses the count while unloaded; the two emptiness checks in the prune and compaction code use
it.

Scan, one write transaction: `BEGIN IMMEDIATE` at the start. If the stored generation differs from the one this ledger
loaded (another connection wrote), metadata is reloaded inside the transaction first, so every lazy load and the commit
see one generation. The scanner gets a `ScanHooks` object:

- `load(cursor)`: reads that cursor's events; called in `scan_file`, `scan_whole_json_file` and `scan_sqlite_file` after
  the unchanged-file early return, and in compaction for the cursors it folds (evicted archives and the old rollup,
  bounded by 4,096 rollup buckets plus the evicted files).
- `flush(key, cursor)`: after each file is scanned, writes the cursor row and, when loaded or new, replaces its events,
  then drops them. Peak memory is the largest single source file, not the history.
- `kept_keys(candidates)`: compaction asks which dedup keys of the evicted events still exist in active or kept archived
  cursors (key only, as today) with one indexed `EXISTS` per candidate. The in-memory mode answers it by walking events
  against the candidate set, without the old all-keys `HashSet`.

Pruning needs no events: archiving a missing cursor is a metadata move (`archive_cursor_preserving_totals` only replaces
or pushes cursors) and the "has events" checks use the stored count, so detached `missing_cursors` keep their history. At
the end every cursor's placement (active key, or archived ordinal from the final vector order) and state is written where
its hash changed, rows that left the store (archive replacement, eviction, old rollup, files without events) are
deleted, the generation is bumped and the transaction commits. Uncommitted pages spill to the WAL, not RAM. Any failure
(load, a cursor changed without being loaded, write, commit) drops the transaction and reloads metadata from the
database, reopening the connection if needed, so the in-memory state always mirrors what is committed, including when a
commit error leaves its outcome unknown.

`scan_without_save` keeps its meaning for in-memory ledgers. In SQLite mode the database is the store, so it runs the
same transaction (it never wrote the JSON file, and still does not).

Query: snapshots and window reports stream from SQLite with exact legacy semantics, inside one read transaction. Cursor
ranks come from `cursors` in that transaction (active by `file_key` BINARY order, equal to the `BTreeMap` byte order of
UTF-8 keys; then archived by ordinal; then the in-memory direct events as the last rank), giving each row the position
`rank << 32 | seq` (rank < 2^31, seq < 2^32, checked; always a positive i64). Pass 1 walks the dedup index group by
`(provider, dedup_key)`, adds direct keyed events of the same group, sorts the group by position, merges it with
`UsageEvent::merge_duplicate` and writes the merged row at its first position into a file-backed TEMP table. Pass 2
merges that table, ordered by position, with each cursor's unkeyed rows in rank then `seq` order and the direct unkeyed
events, and feeds a streaming accumulator in `aggregate.rs` that the existing slice and iterator functions now share.
Events reach the accumulator in the same order and with the same merged values as `deduplicate_events`, so snapshots are
equal, f64 sums included. Rust memory is the largest dedup group plus the per-session/day/model accumulators.

Migration: on open, inside `BEGIN IMMEDIATE`, when the import has not completed and the `cursors` table is empty, the
legacy file is streamed through a `serde` seed (one `FileCursor` in memory at a time): refuse a symlink, skip a UTF-8
BOM, require schema version 3, insert active cursors (a duplicate key replaces the earlier row, as `BTreeMap` did) and
archived cursors in order. Success records `imported`; a missing, invalid or wrong-version file records nothing, so a
legacy file that becomes readable later is still imported while the database holds no cursors. Once the database has its
own cursors a legacy file is never merged in (two histories cannot be merged without double counting); this is logged. A
failed import rolls back and the ledger runs read-only for that open (below); the next open retries.

Recovery and fallback:

- Database unusable (symlink, newer schema version, locked past the timeout, I/O error): the ledger runs read-only in
  memory from the frozen legacy file for this open and writes nothing, so no second history appears. The next open (the
  next host start; a read-only ledger is never released) tries the database again; its offsets are behind, so it re-reads the source
  logs.
- Database corrupt (not a database, or `quick_check` fails at open): it is renamed to `*.corrupt-<unix secs>` with its
  `-wal`/`-shm` (kept for manual recovery, never deleted) and a new database is built from the frozen legacy file plus a
  rescan of the source logs.
- Rollback to an older build: it reads the frozen legacy file and rescans the source logs from those offsets.

Limit, stated rather than hidden: in the last two cases, usage whose source logs were deleted after the migration exists
only in the abandoned database. Today a corrupt cursor file starts empty and is overwritten, so neither case is worse
than the current code; a full JSON mirror would bring back the whole-file rewrites this row removes.

API: wire types and `UsageLedgerService` behaviour are unchanged. `events()` keeps `Vec<Cow<'_, UsageEvent>>` (owned
entries in SQLite mode); `raw_events()` returns `impl Iterator<Item = Cow<'_, UsageEvent>>`, so counting and field access
compile unchanged; both load everything in SQLite mode and are for tests and diagnostics. `snapshot*` keep their
signatures (a failed query logs and returns an empty snapshot); `try_snapshot_local` lets the service keep its last good
snapshot instead. `save_cursor` is a no-op in SQLite and read-only modes (nothing is ever unsaved). The idle release from
PERF-P0-02 stays; it now drops the metadata and the connection.

Files: new `ledger_db.rs` (open, schema, load, persist), `ledger_db_import.rs` (streamed import), `ledger_db_query.rs`
(streamed dedup), `archive.rs` (prune/compaction moved out of `scanner.rs`), `aggregate_tests.rs` (tests moved out of
`aggregate.rs`), and tests. `scanner.rs` and `aggregate.rs` shrink; no file grows past 1000 lines.

Proofs planned: legacy vs SQLite snapshot equality (`assert_eq!` on whole snapshots) over seeded fixtures with duplicates
across files, archived cursors, rollups and direct events; idempotent reopen; corrupt, empty, BOM and wrong-version
legacy files; a corrupt database file is quarantined and rebuilt; a cursor detached by pruning keeps its events;
concurrent append + query from a second connection; a 50,000-event ledger with zero resident events after a scan, and
peak allocation (counting allocator, integration test) during import, incremental scan and snapshot that stays flat
between 5,000 and 50,000 events.

## Phase A · Round 2 answers (round 3 design deltas)

Round 2 (REJECT) kept five P1s. Changes:

- **Lossless rollback and recovery.** The legacy file becomes a maintained rollback checkpoint. Every committed scan that
  changes archived history (a file pruned, replaced, evicted or folded) sets `meta.export_needed` in the same
  transaction; after the commit the ledger streams a legacy-format `usage-ledger-cursor.json` from SQLite (one cursor's
  events in memory at a time, temp file + fsync + rename, `0600`, the `FileCursor` serde format byte-compatible with today)
  and records its fingerprint (length, mtime, SHA-256) with `export_needed` cleared. A failed or interrupted export stays
  pending and is retried on the next scan or open. Archived history is the only history that cannot be re-read from
  the source logs, and the checkpoint always holds all of it, so an older build reading the checkpoint and rescanning
  from its offsets loses nothing. Corrupt-database recovery rebuilds from the same checkpoint with the same guarantee.
  If the legacy file's fingerprint no longer matches the last export (an older build ran and wrote it), the next open
  rebuilds SQLite from that file in one transaction (its history is a superset of the database's archived history at the
  last export; anything newer is still in the source logs).
- **Invalid legacy file.** A legacy file that fails to parse or has another schema version is renamed to
  `usage-ledger-cursor.json.invalid-<unix secs>` (kept, never deleted), then the database starts empty like today. An
  unreadable one (I/O or permission error) blocks persistent scanning: the ledger runs read-only for that open and
  retries next time.
- **Eviction memory.** Compaction no longer collects evicted events. It folds the old rollup (at most 4,096 buckets),
  then streams the evicted cursors' events through the same SQLite dedup engine as snapshots, restricted to the evicted
  cursor ids in their archive order and filtered by a key-only `NOT EXISTS` against the post-reconciliation survivors
  (active plus kept archived cursors, ids written to a TEMP table from the in-memory store, so replaced and evicted
  rows never count). Events arrive in the legacy order with the legacy merges, so the folded rollup is equal, f64 costs
  included. Memory: the largest dedup group plus the bucket map. The scan bound is the largest single source file.
- **Quarantine coordination.** Every open holds a shared `File::lock_shared` (std, Rust 1.89+) on
  `<db>.lock` for the connection's lifetime. Quarantine needs `try_lock` exclusive on that file; if another connection holds
  it, this open runs read-only instead of renaming anything.
- **API.** `scan_without_save` in SQLite mode commits to the database (the only store; the method never wrote the
  database before because there was none, and it still never writes the JSON file); its only callers are tests on
  in-memory ledgers. `raw_events` yields `Cow<UsageEvent>`: its one caller outside the module (the RSS probe) only
  counts. Infallible `snapshot*` log and return an empty snapshot on a database error; the service uses
  `try_snapshot_local` and keeps its last good snapshot.
- **Memory statement.** Snapshot memory is the largest dedup group plus accumulators proportional to sessions, days and
  models in the result, independent of events per session; the 50,000-event test scales events with a fixed session
  count and also scales files at fixed events per file, so both import and scan peaks are measured flat.

## Phase A · Round 3 outcome and decision

Round 3 (REJECT) found two real defects, both adopted: evicted events dedup by **key alone** (as `scanner.rs` did), so
the dedup engine takes the grouping as a parameter; and the checkpoint is exported **inside** the scan transaction
before `COMMIT` with its fingerprint written in the same transaction, so a crash can no longer leave a committed archive
change without a checkpoint (a commit that fails after the rename leaves a checkpoint newer than the database, which
the next open detects by fingerprint and rebuilds from). API: exact signatures are kept (`raw_events` and `events`
borrow from a per-ledger cache filled on demand and cleared by any mutation; `scan_without_save` switches that ledger
to an in-memory store and never persists; infallible `snapshot*` return the last good snapshot after a query error).

Two findings are recorded as limits rather than redesigned, by decision of this lane after three plan rounds:

- A source log deleted between two scans, followed by a downgrade before the next scan, loses that file's events from
  its last scan (the next scan would have archived them and re-exported). Closing it means rewriting the checkpoint
  on every scan, the cost this row removes.
- An older build running **at the same time** as this one on the same data dir is not coordinated by the lock file.
  That configuration already breaks the one-host-per-data-dir rule (see `docs/lanes/goat2_perf_host_memory.md`,
  "one-server-per-machine rule"); a rollback replaces the host binary.

## Phase B · Build

- `ledger_db.rs`: open (symlink refusal, `0600` files, shared lock on `<db>.lock`, WAL, `quick_check`, schema), legacy
  reconcile by fingerprint, metadata load with stored event counts, the scan transaction with `ScanHooks` (load,
  per-file flush, eviction through SQL), finalize (placement/state rows, deletions, archive-change detection),
  checkpoint export before `COMMIT`, poisoned state until committed metadata reloads, quarantine.
- `ledger_db_import.rs`: streamed `serde` seed import (one cursor at a time, BOM skipped, duplicate keys replace,
  `O_NOFOLLOW`), checkpoint export byte-compatible with `serde_json::to_vec(&CursorStore)`, file fingerprint.
- `ledger_db_query.rs`: the two-pass exact-order dedup over the dedup index and a file-backed TEMP table.
- `archive.rs`: reconcile/prune/compaction moved out of `scanner.rs`; eviction folds a stream (`fold_into_rollup` plus a
  final `collapse_rollup_overflow`, the same order as the old batch fold).
- `aggregate.rs`: `SnapshotAccumulator` and `WindowAccumulator`, used by every existing builder; tests moved to
  `aggregate_tests.rs`.
- `mod.rs`: `Backend::{Memory, Database}`; same public signatures (`raw_events`/`events` borrow a lazily filled cache in
  database mode); `uses_database`, `is_read_only`, `try_snapshot_local` added. A read-only ledger stays read-only until the
  next host start, and `service.rs` never releases it (its scans exist only in memory).

Line counts: `scanner.rs` 2373 -> 2087, `aggregate.rs` 1051 -> 665; every new file is under 1000 lines.

## Phase C · Check

Proofs (all in `crates/goat2-host-engines`):

- `ledger_db_tests.rs`: whole-snapshot `assert_eq!` (f64 sums included), plus raw events, deduplicated events, day-start
  snapshots and window reports, against the in-memory ledger through a first scan, appends, a new file, reopen, 280
  deletions with eviction into the rollup, a second eviction and direct events; key-only eviction dedup against
  `dedup_evicted`; streamed import with and without a BOM after every source log is deleted, then idempotent reopen with
  an unchanged legacy file; checkpoint bytes equal to what the old code wrote; an older build's rewrite imported on
  reopen; a corrupt database kept intact under `.corrupt-*` and rebuilt; an archive change that cannot write its
  checkpoint rolls back and commits later with it; `scan_without_save` then reopen; read-only mode with a symlinked
  database and legacy file that keeps a deleted log's usage and leaves the database to the next open; two connections appending and querying; 50,000
  events with zero events resident after scan and snapshot.
- `tests.rs`: the 0600 check now covers the database; the corrupt/incompatible cursor file test also checks the file is
  kept under `.invalid-*`.
- `tests/usage_ledger_sqlite_memory.rs` (counting global allocator, Rust heap; SQLite's C allocations sit outside it,
  bounded by its page cache):

  | Measurement | 5,000 events | 50,000 events |
  |---|---|---|
  | scan peak (10x files, same file size) | 0.15 MiB | 0.58 MiB |
  | held after scan | 0.03 MiB | 0.35 MiB |
  | snapshot peak (10x events per session) | 0.13 MiB | 0.13 MiB |
  | legacy import peak | 0.29 MiB | 0.35 MiB |
  | in-memory ledger, held after scan | | 13.6 MiB |

- Mutation checks: ordering cursors by row id instead of legacy rank fails six parity tests; removing the lazy load in
  `scan_file` trips the "changed without its events loaded" guard, so the scan is refused instead of losing history.
- Host-path RSS, `examples/usage_ledger_rss.rs` (release, this machine, 128,000 events, host defaults), against the
  PERF-P0-02 "after" column:

  | Step | after PERF-P0-02 | this slice |
  |---|---|---|
  | Usage screen open, incremental scan | 95.9-109.3 MB | 22.4 MB |
  | Usage screen closed 200 s ago | 6.3-34.1 MB | 8.2 MB |
  | peer `/mesh/usage?refresh=true` | 93.0-116.9 MB | 16.6 MB |
  | 200 s after that peer query | 6.1-29.6 MB | 7.7 MB |
  | restart: ledger reopened | 51.9 MB | 10.5 MB |
  | restart: rescan + snapshot of 128,000 events | | 15.9 MB |

  The database for this history is 30.7 MB on disk, against a 40.6 MB cursor file that was rewritten after every
  changed scan.

Commands run on the final tree: `cargo test -p goat2-host-engines` (120 lib + 1 integration),
`cargo clippy -p goat2-host-engines --tests --examples --no-deps -- -D warnings`, `cargo fmt --all --check`,
`cargo check -p goat2-host -p goat2-host-ws -p goat2-host-core -p goat2-host-peer --tests`, `pnpm check:ratchets` (no new
file over 1000 lines; the over-1000 count went down), `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`,
`node scripts/check-discipline.ts` (0 findings).

NOT RUN: Windows and macOS builds and tests (`File::lock`, renames and the `O_NOFOLLOW` cfgs are written for both, not
run there); a whole-host RSS comparison on a live host; fault injection for a failed commit or a failed reload (the
poisoned path is covered by review, not by a test); load/flake runs (no test here races a child process).

## Code review

Round 1 (gpt-6.1-terra xhigh, REQUEST-CHANGES): two P1s and three P2s, all fixed with tests. An archive change
whose checkpoint export failed still committed (now it rolls back); a failed reload left a possibly stale store usable
(now poisoned until committed metadata reloads); read-only fallback read a symlinked legacy file; `scan_without_save`
switched to memory so a later `save_cursor` saved nothing (now it commits like `scan`); a read-only ledger never retried
its database.

Round 2 (REQUEST-CHANGES): one P1, introduced by the round-1 retry fix. Switching a read-only ledger to its database
mid-run replaced its in-memory store and dropped scans of logs deleted during the outage. The retry was removed: a
read-only ledger stays resident until the host restarts, as the JSON path kept a ledger whose save failed, and the
next open uses the database. Test: `a_read_only_ledger_keeps_its_scans_and_the_next_open_uses_the_database` deletes a
log while read-only and checks its usage stays. Two rounds are the limit, so this removal was not re-reviewed.

Fix forward (P2, not blocking): a read-only ledger retries only at the next host start. Retrying mid-run safely needs
the in-memory cursors that cannot be re-read (archived since open) carried into the database in the same transaction.

## Bekko on-demand helper (other half of PERF-P1-02, separate slice)

Feasible and kept separate (it sits in `goat2-host-memory`/`goat2-memory`, outside this lane's files). The model manager
already drives the embedder through a small load/unload/`embed_batch` backend interface
(`crates/goat2-host-memory/src/memory/model_manager.rs`) over `goat2_memory::semantic::Embedder`. A helper binary that
implements that interface over stdio (length-prefixed batches of up to 4 texts in, f32 vectors out), spawned through
`goat2_engine_api::spawn_guard` with the scrubbed environment, would move ONNX Runtime and the 130 MB model out of the
host. The idle unload already makes the first recall after idle use the Exact/FTS lanes while the model loads (about
1 s), so a process start adds little on that path. Open questions for that slice: helper crash handling, helper heap
caps (PERF-P1-04 has the pattern) and packaging the binary on all three OSes.
