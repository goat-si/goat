# goat2-client-cache

The mobile client cache (PRD Part 12, P12-10): thread baselines and stream cursors in one SQLite file (WAL),
behind a suspension lifecycle that leaves **no open connection, no transaction and no file lock** whenever iOS may
suspend the app.

## Why

iOS terminates a suspended app with `0xdead10cc` when it holds a file lock on a file in a shared (App Group)
container (Apple TN2408). An open SQLite WAL connection always holds such locks, even when idle: a SHARED lock on
the database file and the dead-man-switch lock on `-shm` (byte 128). matrix-rust-sdk#6495 is the same crash from
an idle WAL connection. A checkpoint or "no statement running" is therefore not enough: every connection must be
closed before suspension. `quiesce_and_close` returns only after `sqlite3_close` succeeded for every connection.

## Shape

- One writer actor: a dedicated OS thread owns the only read-write connection and runs one short
  `BEGIN IMMEDIATE` transaction per write (bounded: 256 deltas, 1024 ops, 8 MiB per write). No caller code and no
  channel wait ever runs inside a transaction. A write busy on another process's lock retries in 50 ms
  `busy_timeout` slices for up to `write_retry_budget` (2 s), or until a drain cancels it.
- A pool of `query_only` reader connections (default 2), opened after the writer.
- Every connection: `journal_mode=WAL` (checked), `busy_timeout=50ms`, `SQLITE_FCNTL_PERSIST_WAL` (the -wal/-shm
  files stay, so a background reopen never creates files on a locked device), `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`
  (close never runs an unbounded checkpoint under an EXCLUSIVE lock), `locking_mode=NORMAL` (checked; never
  EXCLUSIVE), `mmap_size=0`. Writer: `synchronous=NORMAL` (the last commits may be lost on power loss, never torn),
  `journal_size_limit` 4 MiB, `wal_autocheckpoint=0`: no checkpoint runs inside COMMIT (which holds the epoch gate); the writer runs a
  PASSIVE checkpoint every 128 commits between writes, where a drain can cancel and interrupt it.
- Storage invariant: `cursor_seq == baseline_seq + count(deltas)` with deltas contiguous after the baseline. Every
  write commits whole or not at all; `verify_consistency` checks the invariant.

## Lifecycle

| phase | entered by | admits | connections |
|---|---|---|---|
| `Active` | open; first operation after a resume | everything at the current generation | open |
| `Quiescing` | `pause_writes(g)` | `Essential` writes, `Required` reads | open |
| `Draining` | `quiesce_and_close(g, deadline_ms)` | nothing; speculative reads interrupted | closing |
| `Quiescent` | end of the drain | nothing (`Suspended`), never reopens | **0** |
| `Resuming` | `resume_writes(g)` after a close | everything at `g` | reopened by the first operation |
| `Faulted` | an `sqlite3_close` failed | nothing, never reopens | the failed handle stays counted |

Generations: one `u64` that only grows. Lifecycle calls with an older generation are ignored (`Stale`);
`resume_writes` needs a newer one. Work (`write`, `load_scope`, ...) carries the generation it was started under
(`generation()` when the work began) and commits only while that is still the current one: a resume that lands
while a write's transaction runs turns its COMMIT into a rollback with `StaleGeneration`.

Drain: refuse new work; interrupt speculative reads; let admitted work finish until the deadline; then cancel queued
and lock-waiting writes, `sqlite3_interrupt` running statements, and retry the interrupt every 5 ms until every
operation returned; run `wal_checkpoint(PASSIVE)` only if at least a quarter of the budget (and 5 ms) is left; close
every connection; report (`QuiesceReport`). Overlaps:

- `quiesce_and_close` during a drain shortens its deadline, cancels a resume that arrived in between (the app is in
  the background again), waits for it, and once its own deadline passes also interrupts the close-time checkpoint.
- `resume_writes` during a drain returns `Deferred` at once (it must not block `willEnterForeground`): the epoch
  moves now, so the drained work turns stale; the drain still closes everything and ends in `Resuming`.

## Native hook contract

The facade owns the generation: one `u64` per process, passed to every call below. It is **not**
`GoatBackgroundQuiesceModule`'s private `generation` (that one counts background *and* foreground transitions and
never leaves the module). All three calls block: call them on a background queue, never on the main thread.

Since P12-15 this contract is implemented: `ConversationCache` in `crates/goat2-client-ffi/src/cache.rs` owns the
generation and maps the five lifecycle calls below onto `pause_writes`, `quiesce_and_close` and `resume_writes`
(opening the cache lazily and never in the background). On iOS `NativeSuspension`
(`native/ios/Packages/GoatMobileKit/Sources/GoatPlatformCore/NativeSuspension.swift`) runs them on its own serial queue, fed by
`GoatBackgroundGraceSubscriber` and `GoatBackgroundQuiesceModule`, and holds a background task from
didEnterBackground until every participant has no open connection. On Android its twin
(`native/android/libs/goat-platform-core/src/main/java/si/goat/mobile/platform/NativeSuspension.kt`) follows `ProcessLifecycleOwner` (ON_PAUSE, ON_STOP,
ON_START, ON_RESUME). The table is the contract the facade implements:

| iOS event | today's hook | call |
|---|---|---|
| `applicationWillResignActive` | `GoatBackgroundGraceSubscriber` (main queue; starts a 5 s background task) | `pause_writes(g)`, dispatched off the main queue |
| `didEnterBackgroundNotification` | `GoatBackgroundQuiesceModule.registerObservers` | inside `beginBackgroundTask`: `quiesce_and_close(g, budget_ms)` on a background queue, then `endBackgroundTask` |
| background task expiration handler | `GoatBackgroundGraceSubscriber.endTask` | `quiesce_and_close(g, 0)` (returns after the close: one interrupt round plus at most one 50 ms busy wait, or a connection open already in progress) |
| `willEnterForegroundNotification` (the app was in the background) | `GoatBackgroundQuiesceModule` | `g += 1`; `resume_writes(g)` |
| `applicationDidBecomeActive` after a resign that never reached the background | `GoatBackgroundGraceSubscriber` | `g += 1`; `resume_writes(g)` |

Bump `g` **once per return to the foreground**: `willEnterForeground` when the app went to the background, otherwise
`didBecomeActive`. A second bump on the same return would turn the first foreground work (already stamped with the
first new `g`) into `StaleGeneration`, including a COMMIT in flight. Work submitted by an app extension or another
process must open the file with the same settings (WAL, PERSIST_WAL, NO_CKPT_ON_CLOSE): a process without
PERSIST_WAL that closes last deletes `-wal`/`-shm`.

Android maps the same calls onto the process lifecycle (ON_PAUSE -> pause, ON_STOP -> quiesce, ON_START / ON_RESUME ->
resume, one generation per return). `open_connection_count()` and `active_transaction_count()` are the facade's
health checks after a quiesce.

## Tests

- `tests/suspension_50_cycles.rs`: 50 back-to-back active -> resign -> background -> resume cycles with 2 contending
  writer threads, 3 reader threads (pool of 2), another *process* holding the write lock (drain deadline expiry,
  expiration-handler cut-short, resume during the drain), and late completions from the old generation. At every
  closed point: counters at 0, no descriptor of the db files in the process, and a child process sees no lock on db,
  -wal or -shm (`F_GETLK`, `F_WRLCK`, whole file); positive control each cycle: the same probe sees the idle
  connection's -shm lock. After every resume: consistent file, coordinator scope exactly its last acknowledged
  state, every acknowledged delta present, no stale payload committed, no torn snapshot seen by any reader.
- `tests/lifecycle.rs`, `tests/cursor.rs`, `src/tests.rs` (in-transaction resume and deadline, the
  quiesce/resume/quiesce overlap, connection settings, p99 <= 20 ms). The windows inside a running transaction (a resume
  landing before COMMIT, a deadline between two ops of a batch) are reachable only through the `cfg(test)` writer
  hook, so `src/tests.rs` proves the commit-time generation fence and mid-transaction rollback; the 50-cycle suite
  proves the lock and recovery invariants around them.
