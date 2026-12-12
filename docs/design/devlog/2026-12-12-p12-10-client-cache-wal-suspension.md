# P12-10: goat2-client-cache, SQLite WAL suspension lifecycle (iOS 0xdead10cc)

Lane: PRD Part 12 Wave D, PABCD lane on mac-studio. Base: `origin/goat2` @ `e4e4d597d216a3f2461191496a3378a63a34c465`.
Branch: `feat/p12-10-client-cache-wal-suspension`. Class: C3 (new crate; persistence + a lifecycle contract the
P12-8 UniFFI facade and the iOS/Android native modules will call). Merge authority: none (Ready PR only).

## Problem

iOS kills a suspended app with `0xdead10cc` when it still holds a file lock on a file in a shared (app group)
container (Apple TN2408; matrix-rust-sdk#6495 shows the SQLite form: an open WAL connection keeps POSIX locks on the
db/-shm files across suspension). The mobile client cache (P12) will keep thread baselines and stream cursors in
SQLite. It must hold zero connections, zero transactions and zero file locks whenever the app is suspended, without
blocking the main thread or doing unbounded work (VACUUM, forced TRUNCATE checkpoint) on the way down.

## Design

Crate `crates/goat2-client-cache` (layer 0, deps: `rusqlite` workspace (bundled), `thiserror`; dev: `tempfile`,
`libc` (unix)). No Tokio: every call is a blocking call meant for a native background queue / UniFFI thread.

Storage (`schema.rs`, `PRAGMA user_version = 1`):
- `scopes(scope TEXT PK, baseline_seq INTEGER, baseline BLOB, cursor_seq INTEGER, generation INTEGER)`
- `deltas(scope TEXT, seq INTEGER, payload BLOB, generation INTEGER, PK(scope, seq))`
- Invariant (atomic baseline + cursor): `cursor_seq == baseline_seq + count(deltas)`, deltas contiguous
  `baseline_seq+1 ..= cursor_seq`. Every write is one `BEGIN IMMEDIATE` transaction, so an interrupted or failed
  write rolls back whole. `verify_consistency()` checks the invariant for every scope in one read transaction.

Writes (`CacheWrite`): `ReplaceBaseline{scope, seq, payload}` (row upsert, deltas deleted, cursor = seq),
`AppendDeltas{scope, expected_cursor, deltas}` (rejects cursor mismatch or a seq gap with no change),
`RemoveScope{scope}`, `Batch(Vec<CacheWrite>)` (one transaction). Bounded: at most 256 deltas / 1024 ops and
8 MiB payload per transaction (`CacheError::InvalidInput`). Each write carries the lifecycle generation it was started
under and a class: `Essential` or `Optional`.

Reads: `load_scope(generation, class, scope)` (baseline + deltas + cursor in one read transaction),
`list_scopes`, `verify_consistency`. Reads are crate-owned queries (no caller closures run while a connection or
transaction is held). Classes: `Required` or `Speculative`. Results are stamped with the generation they ran under.

Connections:
- One writer actor: a dedicated `std::thread` owning the only read-write `Connection`, fed by an
  `std::sync::mpsc` queue; replies via per-request `sync_channel(1)`. Transactions never span a channel wait,
  a callback or an `await`.
- Reader pool (default max 2) of `query_only` connections, checked out per read and returned.
- Every connection: `journal_mode=WAL` (asserted), `synchronous=NORMAL`, `busy_timeout=50ms`,
  `SQLITE_FCNTL_PERSIST_WAL=1` (sqlite3_file_control, the one unsafe block), `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE=1`
  (close never runs an unbounded checkpoint), `journal_size_limit` 4 MiB, never `locking_mode=EXCLUSIVE`.
- The writer retries `SQLITE_BUSY` (another process, e.g. an extension, holding the write lock) in 50 ms
  busy_timeout slices while the op is still admitted; a cancel flag set at the quiesce deadline stops the retry.
- `open_connection_count()` / `active_transaction_count()`: atomics maintained by a counted connection wrapper
  (incremented on open, decremented after `sqlite3_close` in Drop) and by a transaction guard.
- Writer transaction durations are recorded (`stats()`: count, max, p99) so p99 <= 20 ms is observable.

Lifecycle state machine (`lifecycle.rs`, one `Mutex<Lifecycle>` + `Condvar`; connections in
`Mutex<Option<Inner>>` semantics: `inner: Option<Inner>` inside the lifecycle state):

| phase | entered by | admission | connections |
|---|---|---|---|
| Active | open, first op after resume | all, generation must equal epoch | open (lazy) |
| Quiescing | `pause_writes(g)` (willResignActive) | Optional writes and Speculative reads rejected | open |
| Draining | `quiesce_and_close(g, deadline_ms)` (didEnterBackground) | none; speculative reads interrupted now | open, closing |
| Quiescent | end of quiesce | none (`Suspended`) | 0 (`inner = None`) |
| Resuming | `resume_writes(g)` from Quiescent | all at generation g | reopened lazily by the first op |

- Generations: monotonically increasing u64 from native. `pause_writes(g)`/`quiesce_and_close(g, ..)` with
  `g < epoch` and `resume_writes(g)` with `g <= epoch` are stale and ignored (`LifecycleOutcome::Stale`).
  A write admitted under generation g commits only while the epoch is still g: the writer checks the epoch under an
  epoch gate (a Mutex held by the writer only around its epoch check and COMMIT; `resume_writes` takes it to bump the epoch; see the round-1 table),
  so no stale-generation write commits after a resume, and late completions from the old epoch get `StaleGeneration`.
- `quiesce_and_close`: reject admission; interrupt speculative reads; wait (condvar) for admitted writes and reads
  until the deadline; at the deadline set the cancel flag, `sqlite3_interrupt` the writer and readers, fail queued
  writes with `Interrupted`; when time remains (>= 25% of the budget and >= 5 ms) run
  `wal_checkpoint(PASSIVE)`; close the writer (join) and every reader; set `inner = None`; return a
  `QuiesceReport` (drained, cancelled, interrupted, checkpoint result, open connections after = 0).
  A second call with a shorter deadline (iOS expiration handler: deadline 0) shortens the running one.
- Resume from Quiescing (no close happened) goes straight to Active. Reopen after Quiescent re-runs schema setup
  and `verify_consistency` is available to callers; WAL recovery is SQLite's.

FFI-ready flat surface on `ClientCache` (`Send + Sync`, `&self`): `pause_writes(u64)`,
`quiesce_and_close(u64, u64)`, `resume_writes(u64)`, `open_connection_count() -> u32`,
`active_transaction_count() -> u32`, `phase()`, `generation()`.

Native hook contract: see `crates/goat2-client-cache/README.md` ("Native hook contract"). The P12-8 facade owns
one u64 lifecycle generation; `GoatBackgroundQuiesceModule`'s private counter is not it. No Swift or Kotlin edits in
this slice: the facade that would make the calls does not exist yet, so wiring the modules now would ship an unwired
stub (and every `apps/mobile` production change needs simulator evidence).

## Tests (as built)

- `tests/suspension_50_cycles.rs`: 50 cycles; 2 contending writer threads, 3 reader threads on a pool of 2; every
  15 cycles at 4/9/14 another process (the test binary as a child) holds the write lock: plain deadline expiry
  (20 ms), expiration-handler cut-short of a 60 s drain (`quiesce_and_close(g, 0)` joins), resume during the drain
  (`Deferred`). At every closed point: `open_connection_count() == 0`, `active_transaction_count() == 0`, no fd of
  db/-wal/-shm in the process (`/dev/fd` + `F_GETPATH` or `/proc/self/fd`), and a child probe (`F_GETLK`
  `F_WRLCK` `l_start 0` `l_len 0`) sees no lock; positive control each cycle: the probe sees the idle connection's
  -shm lock. After every resume: `verify_consistency` empty, coordinator scope equal to its last acknowledged
  snapshot (the interrupted batch left nothing), every acknowledged worker delta present byte for byte, stale-
  generation writes/reads/lifecycle calls refused, no reader saw a torn snapshot; at the end no stale payload in
  the file.
- `tests/lifecycle.rs` (5), `tests/cursor.rs` (5), `src/tests.rs` (7, incl. the cfg(test) writer hook tests:
  resume inside a transaction -> rollback + `StaleGeneration`; deadline inside a batch -> whole batch rolled back;
  quiesce -> resume -> quiesce overlap ends `Quiescent` with 0 connections).
- Mutation checks run by hand (reverted): a fake close that uncounts but keeps the handle fails the 50-cycle suite
  at cycle 0 on the fd scan, and with the fd assertion removed, on the child probe (`cache.sqlite is locked`);
  removing the resume-cancel in a joining quiesce fails `background_again_after_a_deferred_resume_ends_quiescent`.
No fixed sleeps in tests; bounded waits panic after 10-30 s instead of hanging.

## Audit A round 2 (Grok 4.7: FAIL) and resolutions

| finding | resolution |
|---|---|
| P0 quiesce joining a drain with a pending resume ends `Resuming` in the background | joining quiesce (generation >= epoch) clears `resume_pending` (cache.rs Draining branch); test `background_again_after_a_deferred_resume_ends_quiescent` (fails with the line removed) |
| P0 a shorter deadline cannot stop the close-time checkpoint | the closing writer's `WriterCancel` is published in `State::closing`; a joiner past its own deadline sets the flag and `sqlite3_interrupt`s (the WAL checkpoint loop checks the interrupt flag); the writer skips the checkpoint when the flag is set |
| P1 `CloseFailed` published as `Quiescent` | new `Phase::Faulted`: admits nothing (`CacheError::Faulted`), never reopens, resume/pause `NoChange`. NOT RUN: no test forces `sqlite3_close` to fail (the crate finalizes every statement before close; there is no handle to leak one) |
| P1 lock proof absent | `tests/suspension_50_cycles.rs` landed with the probe as specified |
| P2 README / generation owner, panic paths | README written; reads hold a `ReadLease` that checks in on drop (also while unwinding); writer catches a panic per write |
| P3 double-counted interrupted reads, generation > i64::MAX | each read slot counts once; `write` refuses a generation above i64::MAX |
| p99 20 ms assertion (rebutted by Grok) | kept: it is the brief's stated bound and it measures transaction time only; proven under load in the C gate (50 runs) |

## Gates

`cargo fmt --all --check`, `cargo test -p goat2-client-cache`, `cargo clippy -p goat2-client-cache --all-targets
--no-deps -- -D warnings`, `python3 scripts/check-layers.py`, `pnpm check:ratchets`,
`node scripts/check-discipline.ts origin/goat2 HEAD`.

## Audit A round 1 (Grok 4.7: FAIL; aside Opus 5.5 advisor) and resolutions

The advisor could not read the worktree (sandbox) and reviewed the design from the brief; its points overlap Grok's.

| finding | resolution (in code: `crates/goat2-client-cache/src/`) |
|---|---|
| P0-1 join/close under the lifecycle lock; Drop-based close can report 0 while the DMS lock stays | `quiesce_and_close` takes `inner` under the lock, **drops the lock**, then closes (cache.rs). The writer closes its own connection on its own thread (`Command::Close`), replies, then exits; the join happens after that reply, never under the lock, once (`Option::take`). `CountedConnection::drop` calls `Connection::close`; on `Err` the handle is kept (forgotten) and stays counted, and the report says `QuiesceOutcome::CloseFailed`. Readers re-check admission after every pool wait (`checkout` loop) and get `Suspended`. |
| P0-2 overlapping iOS sequences | Every transition defined: quiesce with `g < epoch` -> `Stale`; on `Quiescent` -> `AlreadyQuiescent`; on `Draining` -> shortens the deadline, interrupts, waits for the running drain (`Joined`). `resume` during `Draining` bumps the epoch at once (old work becomes stale) and returns `Deferred` **without blocking** (the caller may be on the main thread); the drain still closes, then ends in `Resuming`. Rebuttal: blocking resume until the close finishes, as suggested, would block willEnterForeground. `Resuming` stays as the lazy-reopen phase (admission open, nothing open yet). |
| P0-3 gate over the whole transaction makes in-transaction staleness unreachable and blocks resume behind BUSY | Gate (now a plain `Mutex<()>`) is held only around "epoch == g ? COMMIT" (writer.rs `transact`); BEGIN, busy waits and SQL run without it. A resume landing mid-transaction makes it roll back with `StaleGeneration`. Unit test `resume_inside_a_transaction_turns_the_commit_into_stale_generation` parks the writer between two statements (cfg(test) hook), resumes, releases, and checks nothing committed. |
| P1-4 probe | Child process (the test binary re-run with `--exact` and an env var), `F_GETLK` `F_WRLCK` `l_start 0` `l_len 0` on db, -wal, -shm; positive control on an idle connection (no BEGIN) must see the -shm lock; the lock blocker is a second child that prints a ready line after `BEGIN IMMEDIATE` before any deadline is armed; fd scan via `/dev/fd` + `F_GETPATH` (macOS) or `/proc/self/fd` (Linux). |
| P1-5 p99 assertion flake | Kept the brief's p99 <= 20 ms as a unit test over 300 uncontended commits (transaction time only, read from `stats()`, no `Instant::now()` in an assert) and proven in the 50-runs-under-load gate. |
| P1-6 generation owner | README: the P12-8 facade owns the one u64 lifecycle generation; `GoatBackgroundQuiesceModule`'s private counter is not it. |
| P1-7 open order | The writer always opens first (`ensure_open` spawns the writer before any reader), sets WAL and the schema; readers open READ_WRITE (no CREATE) + `query_only` + the same flags and assert `journal_mode == wal`. |
| P2 | write retry budget (2 s, `Busy`); `AppendDeltas` on a missing scope -> `UnknownScope`; `user_version > 1` -> `UnsupportedSchema`; classes on every read; checked arithmetic in `verify`; writer panic caught per write (admission released, `WriterGone`); state lock never held across SQL except reader/writer open. |
| P3 | `mmap_size = 0`. No root `[workspace.dependencies]` entry: nothing depends on the crate yet and P12-6 inserts `goat2-client-core` on the same line; `members = ["crates/*"]` picks the crate up and `layer = 0` is declared. |

## C gate (post-build) and fix-forward

- Grok 4.7 review of e69f1bf8: **PASS-WITH-FIXES**, no P0/P1. aside Opus 5.5 advisor (code inlined in the prompt):
  **PASS-WITH-FIXES**, no P0.
- Fixed in this PR: `wal_autocheckpoint=0` on the writer (an automatic checkpoint inside COMMIT ran under the epoch
  gate and stalled `resume_writes`); the writer runs a PASSIVE checkpoint every 128 commits between writes, where a
  drain cancels/interrupts it. `CheckpointResult.busy` (always 0 for PASSIVE) became `complete`
  (`log_frames == checkpointed_frames`). `CloseFailed` doc matches `Faulted`. README hook contract: one generation
  bump per return to the foreground (willEnterForeground after a background, else didBecomeActive); extensions must
  use the same file settings. The 50-cycle suite now requires stored worker deltas to equal the acknowledged ones
  exactly (none lost, none committed behind an error reply) and only builds on macOS/Linux (no vacuous fd scan).
- Rebutted: "the 50-cycle suite never reaches the commit-time fence / a mid-transaction rollback" (advisor P1). True,
  and by design: those windows are reachable deterministically only through the `cfg(test)` writer hook, which an
  integration test cannot reach without a self dev-dependency (`scripts/check-layers.py`); `src/tests.rs` proves
  them and each was shown RED with its fix removed.
- Fix-forward (not done): reader/writer open happens under the state mutex (a drain's expiration call can wait behind
  one open); speculative-read interrupt can land between statements (counted as an attempt); lifecycle calls accept
  generations above i64::MAX (writes then refuse them); the 50-cycle waits on the blocker queue spin with
  `yield_now`.
- Load proof (AGENTS.md fake-child rule) on mac-studio (16 cores): 50 runs of all four test binaries,
  `RUST_TEST_THREADS=4`, 4 parallel copies, a busy loop on every core: see the PR for the run on the final head.
- NOT RUN: a forced `sqlite3_close` failure (`Phase::Faulted` path); Windows build of the crate (the stress file is
  macOS/Linux only; the library has no unix-only code); simulator wiring (P12-8 facade does not exist yet).
