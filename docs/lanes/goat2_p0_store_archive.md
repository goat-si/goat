# Lane goat2_p0_store_archive: GOAT 1 storage issues checked on GOAT 2

Rows: `docs/prd/catchup/P0.md:32` (P0-02.4), `:33` (P0-02.5); `docs/prd/catchup/P1.md:45` (P1-03.2), `:46`
(P1-03.3). Owner crates: goat2-thread-store, goat2-host-store, goat2-host-cli. Checked against `origin/goat2`
`18f04601874`; GOAT 1 at `origin/dev` (`~/Developer/goat`).

## Verdicts

| Row | GOAT 1 source | Verdict | Proof |
|---|---|---|---|
| P0-02.4 | #3865, PR #4026 (closed unmerged) | N/A | guard test `tests/history_growth.rs`; evidence below |
| P0-02.5 | #3282 | N/A | evidence below |
| P1-03.2 | #3357, #3434, #3740 (7 items) | N/A in this lane's crates; 4 of the #3740 items belong to other crates | evidence below |
| P1-03.3 | #3533 | N/A | probe test `tests/pinned_reader.rs` (green on first run, kept as a guard) |

## P0-02.4: settled history, budget, archive watermark, doctor

GOAT 1's database grew to 20x `historyBudgetBytes` because it kept every superseded update of a node or turn item
in SQLite, and `goat doctor` could only reclaim SQLite free pages. None of these mechanisms exist on GOAT 2:

- **No superseded history.** `goat.jsonl` takes finished items only; an `item.completed` that is still streaming
  or non-terminal is refused (`crates/goat2-thread-store/DESIGN.md` "Write protocol" step 2), so deltas never
  reach disk. The one line the store writes on its own per run, `checkpoint`, copies the card and fold, which
  hold present state (queues, open requests, running children: `crates/goat2-contracts/src/log.rs:1186-1254`);
  the only list that could grow, native agents, is capped at 256 (`crates/goat2-thread-store/src/fold.rs:93-94`).
  `tests/history_growth.rs` shows a checkpoint after 300 runs is no larger than after 10.
- **Measured on lidge's live `~/.goat2`** (74 threads, sizes only): logs 8.0 MB, of which item.completed
  6.4 MB and checkpoints 0.52 MB (6.5%; median checkpoint 2.9 KB, largest 13 KB); tool-output blobs 12.1 MB;
  `cards.sqlite` 0.4 MB. Storage tracks content; there is no multiplier comparable to GOAT 1's 20x.
- **Long threads are compacted already.** Above 64 MiB a log's history moves into sealed zstd segments
  (`DESIGN.md` "Compaction"; zstd level 3 on the live logs: 8.1 MB -> 1.0 MB).
- **Archive watermark race (PR #4026).** A resume never reads across the compaction cut: a cursor older than the hot
  file's first line gets `too_far_behind` and a snapshot (`crates/goat2-thread-store/src/store.rs:3856-3859`),
  and the swap happens under the thread lock (`DESIGN.md` "Compaction" step 2). The store registers a subscriber
  under the same lock as appends (`store.rs:3776-3791`), and the host's thread subscription attaches its live
  watch before it replays (`crates/goat2-host-ws/src/ws/mod.rs:4335`) and skips replayed lines by seq (`:4419`),
  which is PR #4026's "subscribe before reporting sync".
- **Doctor.** GOAT 1's `goat doctor` reports SQLite size and free pages and runs a VACUUM
  (`apps/server/src/cli/doctor.ts:72-160`). GOAT 2's SQLite files are caches that reclaim free pages while the
  host runs: `cards.sqlite` uses `auto_vacuum = INCREMENTAL` with a bounded `incremental_vacuum` and a passive
  checkpoint every 128 writes (`crates/goat2-thread-store/src/index.rs:178`, `:191-206`), `search.sqlite`
  the same (`crates/goat2-host-search/src/search/mod.rs:292`, `:623`).

Open for the owner (not a GOAT 1 defect, so not built here): a history budget that deletes kept content would
contradict the owner decision of 2026-12-01 to keep tool output (`docs/lanes/PART1.md` "Fixed decisions"), and
compacting settled threads under 64 MiB would reverse `tests/compaction.rs:299`
(`a_thread_under_the_threshold_is_never_compacted`). A read-only `goat2 doctor` storage report (bytes per thread,
leftover `goat.jsonl.torn-<n>` files) would be new GOAT 2 work, not a GOAT 1 port.

## P0-02.5: `(thread_id, item_id)` scope for provider items

GOAT 1 keyed projected turn items by item id alone, so a fork reusing a provider id moved the parent's row. On GOAT 2
each thread's items live in its own folder (`threads/<threadId>/goat.jsonl`, `DESIGN.md` "On disk"); a fork's lines
are written to the fork's log and its inherited history is read from the parent's log
(`crates/goat2-host-ports/src/core/fork/history.rs:43`). No store table is keyed by item id: `cards.sqlite` holds cards
only (`index.rs:152-172`). The other persisted copies are scoped by thread: search rows are
`UNIQUE (thread_id, message_id, run_id)` (`crates/goat2-host-search/src/search/mod.rs:94`, which also covers ACP
ids restarting within one thread), `get_turn_item` pages only the named thread's log (`commands.rs:7240`), and the
host's live item maps are per thread (`crates/goat2-host-core/src/core/mod.rs:467`).

## P1-03.2: large-database migration timeout and concurrent CLI migration

- #3357 (first start runs a long migration, a 60 s ready timeout kills it, every retry starts over): GOAT 2 never
  migrates the log (per-line `v`, `docs/lanes/PART1.md` "Fixed decisions"). `cards.sqlite` is a cache rebuilt on a
  schema mismatch from each thread's card.json and log tail (1,000 threads in 104 ms, `DESIGN.md` "Measured
  startup"); the search index fills in the background after the first cards frames (`docs/PROVENANCE.md:1655`).
  An SSH host's health wait reports an error but does not stop the remote service
  (`crates/goat2-host-service/src/ssh/host_prepare.rs:1411-1467`).
- #3434 (a server started during a CLI migration exits 78): only the server opens the store
  (`crates/goat2-host/src/server.rs:493`; every other `LaneAStore::open` is in a test), so no CLI command holds
  `store.lock`.
- #3740: #3640 (rollback error hides the original): the index's transactions roll back on drop and return the
  original error (`index.rs:288`), N/A. #3355 (migration 026 test) and #3470 (desktop window during a long
  upgrade): no GOAT 2 migration, N/A. Outside this lane's crates: #2423 memory catch-up blocking readiness
  (goat2-host-memory), #3289 and #3587 mobile local database (apps/mobile), #3344 macOS Keychain in dev launches
  (apps/desktop).

## P1-03.3: outside readers pinning the WAL

GOAT 1's writer worker refused writes while the WAL stayed past its limit. GOAT 2 has no such gate: `cards.sqlite`
only runs `PRAGMA wal_checkpoint(PASSIVE)` (`index.rs:191-206`), and `search.sqlite` tries `TRUNCATE` only with a
zero busy timeout (`crates/goat2-host-search/src/search/mod.rs:292-318`). `tests/pinned_reader.rs` holds an outside
read transaction on `cards.sqlite` across 150 creates and appends (more than the 128-write maintenance interval):
every write succeeds, the reader keeps its snapshot, the checkpoint stays behind, and after the reader leaves the WAL
checkpoints fully and the index reopens without a rebuild.
