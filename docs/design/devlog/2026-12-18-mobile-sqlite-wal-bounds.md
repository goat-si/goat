# Mobile SQLite WAL and cache bloat

- **Base (`origin/goat2`)**: `63f13bd116`
- **Class**: C3 (persisted client caches in two SQLite files, shared client-runtime encoding, two list screens)
- **Goal**: bound `goat-client.db` and `goat-hot-shell.db` (file and WAL) on phones paired to many machines, and stop
  cache writes from freezing the JS thread.

## Evidence (reported by the coordinator, 2026-12-18, iPhone 15 Pro Max paired to 20 machines)

- `goat-client.db` 85.33 MB plus a 43.00 MB WAL. `client_cache`: 231 threads (34.75 MB, largest 1.27 MB), 180 pull request
  responses (7.06 MB), one server config (1.82 MB). `shell_cache_rows`: 8,432 rows.
- `goat-hot-shell.db` 5.86 MB plus a 4.28 MB WAL: 18 sealed display copies (2.18 MB), 29 thread baselines (3.14 MB).
- Time Profiler: the Hermes JS thread is the top CPU consumer, 329 young-GC samples in 6 s, RAM +2.5 MB/s;
  shell row encoding and parsing show up.

## Root causes (read at the base commit)

1. Sizing copied every payload: `LENGTH(CAST(payload AS BLOB))` in `apps/mobile/src/persistence/mobile-database.ts:570,683,890,895`,
   run by the throttled prune (every 25 writes or 60 s) over the whole table.
2. No WAL bound: the open PRAGMAs (`mobile-database.ts:363`, `hot-shell-store.ts:139-147`) set no
   `journal_size_limit`, and the only `wal_checkpoint(TRUNCATE)` ran in the scope finalizer (`mobile-database.ts:353`),
   which iOS skips when it ends a suspended app. `withExclusiveTransactionAsync` opens a new connection per
   transaction in expo-sqlite, so connection settings did not reach the writer connections either.
3. Budgets sized for a desktop: 200 MiB / 500 threads (`mobile-database.ts:31-32`); a 4 MiB cold index per machine
   (`shell-cold-index.ts:22`); 24 MiB of thread baselines with bot conversations never evicted
   (`thread-baseline-retention.ts:12-17`); 40 artifact texts of up to 1 MiB and unbounded details per machine
   (`artifactsCache.ts:11-13,134-140`); no cap on `hot_shell_kv` as a whole.
4. `shell_cache_rows` was never pruned: removed or unreachable machines kept their rows forever.
5. Encoding cost: every thread save re-encoded the whole record (`threadCacheEncoding.ts:35-54`); every server config
   save re-encoded all providers (`environment-cache-store.ts:421-434`); after a launch the loaded shell rows had no source
   object (`shell-cache-rows.ts:98-103`), so the first save of each machine encoded every row again.

## Changes (branch `goat/fb640289`)

- `goat-client.db`: `octet_length(payload)` everywhere; on open `auto_vacuum = INCREMENTAL`, `journal_size_limit = 4 MiB`,
  `cache_size = -2000`, repeated inside every exclusive transaction; budget 48 MiB / 100 threads; shell rows of an
  environment that wrote nothing for 30 days are dropped whole (rechecked inside the transaction; environments with a
  queued note are kept); an identical save (not pull requests, whose age decides expiry) writes no page; `trimStorage`
  runs a bounded `incremental_vacuum` (or one `VACUUM` that converts an older file once 16 MiB of it is free pages),
  `wal_checkpoint(TRUNCATE)` and `shrink_memory`. Legacy file caches and the legacy database are deleted only on a launch
  after the one that copied them, once the copy reads `user_version >= 2`.
- `goat-hot-shell.db`: `journal_size_limit = 2 MiB`, auto-vacuum, `cache_size` on open; a 6 MiB budget whose trim evicts,
  least recently written first: sealed display copies and artifact texts, ordinary thread baselines with their cursors,
  bot baselines, whole shell indexes with chunks, legacy baseline and cursor. Display revocation epochs and query fences,
  preferences, drafts and cursors on their own are never evicted. The client never resumes from a cursor without its
  baseline (`packages/client-runtime/src/goat2/shellMethod.ts:455-456`), so an evicted baseline means a full subscribe.
- Budgets: thread baselines 24 ordinary / 3 MiB in total (bots evicted after every ordinary thread, never the one being
  saved); shell cold index 1 MiB per machine; artifact texts 1 MiB in total and 512 KiB each, 16 texts and 32 details per
  machine.
- Shell rows: a shell over 2,048 rows is stored not at all (the cached shell is a resume base, so a partial one would lose
  threads on resume); loaded rows are bound to their decoded objects so the first save after a launch encodes only changed
  rows.
- Encoding: per-row `WeakMap` JSON for messages, runs, turn items and visible rows, and for server config providers; a 4 MiB
  per-thread cap (the stale row is removed); 2 ms slices with a host timer; a wait while lists scroll (signal from
  `ThreadFeed` and `HomeScreen`, bounded at 2 s); latest write wins per thread.
- Trim triggers: after each throttled prune (not awaited), on the app's background flush (AppState leaving "active",
  throttled to one per 5 s) plus once after the first write that flush starts, and `trimMobileCacheStorage()`.
- Not changed: the runtime already coalesces thread and shell cache writes through a sliding queue of one, at most every
  30 s on mobile, flushed on background (`packages/goat2-client/runtime/state/cachePersistence.ts:5-52`).

## Review round 1 (gpt-6.3-astra, high, default tier) on `70cf91e3b6`: 0 P0 / 2 P1, fixed

- P1: the hot-shell trim wrote the shortened baseline index before deleting the keys, so a failed delete
  left baselines the index no longer listed (unpairing finds them through the index). Now the keys are
  deleted first and the index is rewritten only after (`hot-shell-store.ts`, trimSync).
- P1: latest write wins reused generation numbers after a save finished, and `removeThread`/`clear` did
  not stop a save that was still encoding. Tokens are now never reused, removal and clear drop them,
  the check runs again right before the write, and an overtaken oversized save no longer deletes the
  newer row (`environment-cache-store.ts`, saveThread).
- P2 fixed: the legacy database is deleted only behind a `goat-client.db.legacy-copied` record that
  this version writes after publishing its own copy, main file before WAL (an install migrated by an
  older version keeps its legacy file, as GOAT 1 always did); trims asked for while one runs queue one
  merged trailing pass, and the background trim runs after the cursor flush; artifact texts are measured
  in UTF-8 bytes; one write's scroll wait is bounded over all its slices; the prune rechecks the notes
  outbox and `updated_at` inside its transaction; an older hot-shell file is converted to incremental
  auto-vacuum on the way to the background. P3: the devlog's trailing blank line.
- Each of these has a test that fails on `70cf91e3b6` with an assertion (the queued-pass test fails
  there because `afterPrune` did not exist) and passes now.
- Also: the hot-shell trim after a prune runs at most every 10 minutes (it is synchronous on the JS
  thread); storage maintenance moved to `apps/mobile/src/connection/cache-storage-maintenance.ts`.

## Review round 2 (same reviewer) on `7540fc281e`: 0 P0 / 1 P1, fixed

- Round-1 fixes confirmed by the reviewer.
- P1: the token check did not order database calls. expo-sqlite may run a queued INSERT and a later
  DELETE concurrently on the native side, so an older write could land after a removal, a clear or a
  newer save. Thread-row mutations (a save's write, an oversized save's delete, a removal, an
  environment clear) now hold one store lock until the database call finishes, with the token
  checked under it (`environment-cache-store.ts`, `threadRowLock`).
- P2: artifact texts are limited by their stored (escaped) size; the hot-shell rebuild is decided when
  the pass runs and skipped while the app is in the foreground (`cache-storage-maintenance.ts`).
- P3: the prune reports only rows its transaction removed; a legacy cleanup interrupted after the main
  file finishes on the next launch.
- Also: `mobile-database-legacy-caches.ts` no longer imports `mobile-database.ts` (the full suite's
  dependency-graph test found the cycle).
- Each fix has a test that fails on `7540fc281e` with an assertion and passes now.

## Fix verification of round 2 on `98806d5f9d`: 0 P0 / 0 P1, approved

- All five round-2 repros fixed (the reviewer reran them against the real store SQL on node:sqlite).
- P2 fixed forward: a removal or clear interrupted while it waited for the lock was dropped (the
  runtime can end a thread scope right after a deletion). Both are now uninterruptible through the
  lock and the database call; the test fails on `98806d5f9d` and passes now.

## Verification (observed on this branch)

- Fail-first: with the base production files swapped back, the new and changed tests fail with assertion errors (for
  example `expected 153 to be less than or equal to 7` JSON encodes on the first save after a launch, 300 stale shell rows
  kept, `journal_size_limit -1`, a 4 MiB record encoded, two writes where the newer should win). Tests of new functions
  (`makeCacheWriteSlicer`, `trimSync`, `planHotShellEviction`, `makeCacheStorageMaintenance`) fail there only because the
  function is missing.
- `pnpm exec vp test run` in `packages/client-runtime` on `98806d5f9d`: 420 files, 5,089 tests passed.
- `pnpm test` in `apps/mobile` on `98806d5f9d`: 1,220 files, 12,200 passed, 1 skipped. The last commit changes
  only `environment-cache-store.ts` and its test file (30 passed).
- `pnpm run typecheck` in `apps/mobile` and `packages/client-runtime`: exit 0 on the final head. `pnpm lint:oxlint`: exit 0. `pnpm check:ratchets`: exit 0.
  `node scripts/check-discipline.ts origin/goat2`: 0 findings. `git diff --check`: clean.
- Device SQLite: expo-sqlite 58.0.13 bundles SQLite 3.53.3 (`octet_length` needs 3.43); the test runtime uses 3.54.0.

NOT RUN: iOS Simulator Release Hermes boot and screenshot (the coordinator runs it).
NOT RUN: on-device before/after file and WAL sizes and a Time Profiler run on the 20-machine phone.
NOT RUN: Android device or emulator run.
