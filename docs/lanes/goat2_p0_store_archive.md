# Lane goat2_p0_store_archive: GOAT 1 storage issues checked on GOAT 2

Rows: `docs/prd/catchup/P0.md:32` (P0-02.4), `:33` (P0-02.5); `docs/prd/catchup/P1.md:45` (P1-03.2), `:46`
(P1-03.3). Owner crates: goat2-thread-store, goat2-host-store, goat2-host-cli. Checked against `origin/goat2`
`18f04601874`; GOAT 1 at `origin/dev` (`~/Developer/goat`).

## Verdicts

| Row | GOAT 1 source | Verdict | Proof |
|---|---|---|---|
| P0-02.4 | #3865, PR #4026 (closed unmerged) | FIXED (superseded checkpoint copies); rest N/A | red-first `tests/history_growth.rs` (30.3 MB hot log after 300 runs before, <= 8 MiB after); evidence below |
| P0-02.5 | #3282 | N/A | evidence below |
| P1-03.2 | #3357, #3434, #3740 (7 items) | N/A in this lane's crates; 4 of the #3740 items belong to other crates | evidence below |
| P1-03.3 | #3533 | N/A | probe test `tests/pinned_reader.rs` past GOAT 1's pause thresholds (green, kept as a guard) |

## P0-02.4: settled history, budget, archive watermark, doctor

GOAT 1's database grew to 20x `historyBudgetBytes` because it kept every superseded update of a node or turn item
in SQLite, and `goat doctor` could only reclaim SQLite free pages.

**Defect found and fixed: superseded checkpoint copies.** `goat.jsonl` takes finished items only (deltas are
refused, `DESIGN.md` "Write protocol" step 2), but after every `run.finished` the store writes a `checkpoint`
that copies the whole card and fold (`crates/goat2-thread-store/src/store.rs:3433`), and only the newest copy is current. The fold keeps up to 256 native agents, settled ones
included (`fold.rs:93-94`, `:149-190`), so in a thread whose runs start provider-native subagents each copy
reaches ~174 KB. Red on `18f04601874`: 300 runs of ~1 KB content each left a 30.3 MB hot log (~135 KB per run),
and nothing compacted it before 64 MiB (review finding, terra xhigh round 1). Fix: `compaction_due` also cuts
a hot file past 4 MiB whose lines are more than half checkpoint copies this process wrote
(`store.rs:369-376`, `Slot::hot_checkpoint_bytes`), through the existing compaction path
(no format or contract change). zstd keeps the near-identical copies in a few hundred bytes each (probe: 400
such runs sealed into a 217 KB segment). `tests/history_growth.rs` now asserts a hot log <= 8 MiB after 300
such runs with every line still readable in order and the same fold after a reopen; a second test keeps plain
runs' checkpoints flat. Review round 2 P2, fixed forward red-first: a swap reset the count to zero although the
checkpoints appended during the compression stay in the hot file; it now subtracts only the copies before the
cut (`checkpoint_copies_appended_while_a_compaction_runs_still_count_after_its_swap`). Limit (round 2 P2,
documented): the count starts at zero when a process opens a thread, so after a restart a hot file is cut once
new copies outweigh what was there (or at 64 MiB); frequent restarts weaken the 4 MiB rule to the 64 MiB one.

The rest of the GOAT 1 mechanism does not exist on GOAT 2:

- **Present state only, otherwise.** Apart from native agents, the fold holds queues, open requests and running
  children (`crates/goat2-contracts/src/log.rs:1186-1254`), so plain runs' checkpoints stay flat.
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
zero busy timeout (`crates/goat2-host-search/src/search/mod.rs:292-318`), and search indexing is queued after the
store append has returned (`crates/goat2-host-search/src/search/wrapper.rs:177-187`), so it cannot hold back a store
write. `tests/pinned_reader.rs` holds an outside read transaction on `cards.sqlite` across 4,000 finished runs: the
WAL passes GOAT 1's pause thresholds (32,768 frames, `sqliteWriterWorkerSource.ts:127`, and the 64 MiB
`journal_size_limit`) while every write succeeds and the reader keeps its snapshot; after the reader leaves the WAL
checkpoints fully, the next writes cut it back under the limit, and the reopened index loads without a rebuild with
every run in it.
