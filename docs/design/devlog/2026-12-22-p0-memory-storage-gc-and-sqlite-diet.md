# P0: memory storage GC, cold-storage starvation and SQLite diet

- **Date:** 2026-12-22
- **Branch:** `feat/p0-memory-storage-gc-and-sqlite-diet`
- **Base SHA:** `0d6a765007` (`origin/goat2`)
- **Work class:** C4 (storage, data retention, deletion)
- **Status:** built; final independent review and pull request pending

## 1. Measurements

One busy hub Mac, read-only, allocated blocks (`du -xk`), 2026-12-22. Folders made of file-system
clones (`worktrees/`, `trash/`) count shared blocks more than once, so those rows are upper bounds.

| Item | GiB | Automatic cleanup today |
|---|---|---|
| `worktrees/` | 279.0 | Yes (retention rules, keep 15). One worktree alone is 132.8 |
| `providers/` (one Antigravity profile) | 42.1 | **None** |
| `trash/worktrees/` (2 entries moved 2026-12-22) | 28.4 | Yes, 7 days after the move |
| `antigravity-tmp/` | 7.15 | **None** (removed only with the provider instance) |
| `threads/` | 4.59 | Cold storage, starved (section 2.1) |
| `repos/` | 2.78 | Not audited |
| `desktop/` (Chromium caches and profile) | 2.45 | Not audited |
| `search.sqlite` | 0.47 | Vacuum runs, but there is nothing to reclaim (section 2.4) |
| `usage-ledger-cursor.sqlite3` + `.json` | 0.24 | Usage history and its rollback checkpoint |
| `hub-transfer.sqlite` | 0.08 | Bounded: one slot, 128 MiB limit |
| `memory/` | 0.07 | `.sessions` and `.receipts`: **none** (section 2.2) |

Inside the provider profile: `brain/` 25.9 GiB, `conversations/` 15.4 GiB, `log/` 0.45 GiB. By whether
GOAT still names the conversation:

| Conversation id found in | brain + conversations |
|---|---|
| a thread card | 33.3 GiB |
| thread logs only | 4.6 GiB |
| neither | 3.4 GiB |

The diagnostics storage walk stops after 20 s and then reports partial totals
(`crates/goat2-host-diagnostics/src/storage.rs:45`). That is the likely reason it showed 26 GB for
`providers/` (inferred, not reproduced).

## 2. Why automatic compaction did not shrink the folder

1. **Cold storage starves after every host start.** The pass is wired
   (`crates/goat2-host-core/src/core/host_services.rs:384`) and had sealed 1,097 segments. But
   `run_cold_pass` counts every candidate against the 25-thread tick limit, including threads with
   nothing left to do (`crates/goat2-host-store/src/store/cold_pass.rs`, `started += 1`), candidates come
   oldest first, and "already cold" (`cold_seq`) lives in memory only. Measured: 1,162 candidates, 263
   needing a pack, 892 finished ones ahead of the median: about 40 ticks, or 10 hours of calm uptime,
   after each restart. The newest pack is 16 minutes older than a host restart on 2026-12-21; none since.
2. **A busy machine never compacts.** `cold_tick_held_by` skips a tick for any load or CPU reason with no
   limit on consecutive skips. The hub was held by load 1.7 per core when measured. How many ticks were
   skipped is unknown: the loop does not log a held tick.
3. **The largest folders have no cleanup path at all.** `antigravity-tmp` is removed only when the provider
   instance is deleted (`crates/goat2-host-engines/src/providers/instances.rs:568`). It is the agents'
   `TMPDIR`, so every test run inside an agent leaves its temp folders there, outside the reach of the
   operating system's own temp cleanup. 17,074 of 20,519 entries (4.45 GiB) are untouched for 7 days.
   Provider conversation state has no path either.
4. **`search.sqlite` is large by format.** Freelist: 1 page of 120,269. A full FTS5 optimize and vacuum on
   a copy gave 470 to 453 MB. It holds 55 MB of text, a 248 MB trigram index, and 60 MB of
   `messages.cjk_bigrams`, a copy of terms `pair_search` already indexes. `compact_storage` runs only on request.
5. **`.sessions` and `.receipts` have in-memory caps but no disk retention**
   (`MAX_RECEIPT_THREADS` evicts RAM only, `receipts.rs`). #7015 covered memory pages, `## History` and
   `.archive`, not these sidecars.

## 3. Changes

| Slice | What it does now | Where |
|---|---|---|
| **S1 cold storage** | A finished thread is recorded in `cold-threads-v1.jsonl` with the head it was finished at, so a restart does not check it again; threads with unpacked tool output come first; a no-op does not use the 25-thread limit. Load or CPU holds at most 4 ticks in a row, and none while 200 or more threads wait or the disk is low (then the idle limit is 24 hours). Memory, thermal and event-loop pressure still hold every tick | `goat2-thread-store/src/store/cold.rs`, `goat2-host-store/src/store/cold_{pass,loop}.rs` |
| **S2 memory sidecars** | `.sessions` and `.receipts`: 14 days, then oldest first above 8 MiB per folder, never within 7 days. Session files go only when their scope reads exactly `shared` | `goat2-host-memory/src/memory/sidecar_gc.rs` |
| **S3 agent temp** | Entries of the agents' temp folders unused for 7 days. The native program no longer gets this private folder as its temp folder | `goat2-host-diagnostics/src/reclaim/`, `goat2-engine-acp/src/agents/antigravity_launch.rs` |
| **S4 search index** | Two-character terms are stored once, in `pair_search`; older rows are cleared in batches, then incremental vacuum | `goat2-host-search/src/search/` |
| **S5 provider data** | Build caches with a valid `CACHEDIR.TAG` below `brain/<id>/scratch`, provider logs, and conversations nothing names. Sessions GOAT makes for one answer are marked when they end and go after a day | `goat2-host-diagnostics/src/reclaim/` |
| **`storage.usage` / `storage.clean`** | Removed worktrees in `trash/` (at once) and the four areas above are `removable`, never selected by default. A size the scan could not finish says `partial` | `goat2-host-diagnostics/src/storage.rs` |

### Rules of the provider cleanup

- **Two triggers.** 7 days without use, or above the high mark (temp 4 GiB, caches 8 GiB, logs 100 MiB) or on a
  low disk: oldest first down to the low mark, never within 24 hours (temp: 3 days). Unnamed conversations
  always get their full 7 days.
- **Kept whatever its age:** an active run, a live session, a held `presence/<id>.lock`, anything a process has
  open or works in, a Git checkout, a socket, another file system, and any tree not read completely. If the open
  files cannot be listed, nothing is removed.
- **Unnamed means searched for.** A first scan showed 728 conversations without a card or log, but other
  conversations name 305 of them (started agents). So the cleanup reads every thread, database and
  conversation for the id, or either half of it. A read error keeps all of them.
- **Removal:** move aside, check again, delete. An entry used in between goes back.
- **It cannot stall silently.** `storage-reclaim.json` holds, for each area and for thread compaction, bytes before
  and after, why entries stayed, passes held back in a row and the last progress. Three passes with work left
  and nothing removed become a `warning` in `host.diagnostics` (`storageReclaim`).
- Automatic removal runs on macOS and Linux only; Windows has no check for files in use yet.

## 4. Not changed, and why

- **No zstd of provider text files (about 15.9 GiB).** The condition was a real resume on a copy with the files
  replaced. That could not be shown: a disposable profile has no sign-in, and both the plain and the compressed
  copy stopped at `Authentication required`. Evidence against it: one saved conversation cites
  `steps/*/output.txt` 96 times and `tasks/task-*.log` 64 times by path, and those paths would no longer exist.
- **No use of the provider's own clean and compact commands.** The clean command needs a filter, cannot tell which
  conversations are unnamed, and works on the person's own profile by default. The compact command changed
  stored `executor_metadata` on copies (7 to 47% smaller), so it is not proven lossless.
- **`conversation_summaries.db`** belongs to the running provider program; GOAT does not write to it.
- **`usage-ledger-cursor.json`** is the rollback checkpoint older builds read, rewritten on purpose
  (`usage_ledger/ledger_db_import.rs:3`).
- **`hub-transfer.sqlite`, `remote_cards.sqlite`, `.history` (16 MiB cap).** Bounded, or about 10 MB to gain.
- **Files of conversations that threads still use**, except the tagged build caches above.
- **`providers/` in the Settings category totals.** It fits none of the existing categories; `storage.usage` lists it.

## 5. Expected effect on the measured machine

Estimates from read-only measurements, not results: agent temp about 4.45 GiB at 7 days, build caches about
6.9 GiB, provider logs up to 0.4 GiB, unnamed conversations below 3.4 GiB, thread packs about 0.2 GiB, search
about 75 MB, memory sidecars 25 to 30 MB.

## 6. Verification

Red first, on the base code:

- S1: 31 candidates, 25 finished threads used the limit, 0 blobs packed, 4 files still loose.
- S4: 124 bytes of duplicate terms in the fixture.

RESULTS_PENDING
