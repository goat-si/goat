# Host append off the Tokio async workers (lane L3, P1-1 and the core of P0-2)

## Goal

A durable append (`Host::append` and its siblings) never parks a Tokio core worker thread: not on
the per-thread publish order mutex, not on the store's `fsync` / group `F_FULLFSYNC` / `Condvar`,
and not behind another thread's disk sync through the approval values' publication `RwLock`.
Durability and per-thread ordering stay exactly as they are: no line reaches a subscriber, the WS
or memory before its write and sync completed, and one thread's lines are written, synced and
published in FIFO order.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `2da68aee7d` (2026-12-21).

- Reported (lane brief, live profile of a Nightly host): 283 event-loop stalls at low machine load,
  p50 1,681 ms, p90 3,603 ms, max 4,489 ms; 11 Tokio core workers each spent 12-18% of samples in
  `__psynch_mutexwait` (a pthread mutex wait: `std::sync::Mutex` on Apple platforms).
- Inferred from code at `2da68aee7d`:
  - `crates/goat2-host-core/src/core/host_publish.rs:91` `Host::append` is synchronous and is called
    from async tasks (actor, commands, bots).
  - `host_publish.rs:341-343, 425-427, 450-452, 515-517, 545-547`: each write path locks the thread's
    `publish_order` (`std::sync::Mutex`) and the global `approval_values().publication()` read guard,
    then holds both across the whole store call and the publish.
  - The store call blocks: `crates/goat2-thread-store/src/store/write.rs:104` `write_log` ->
    `write.rs:183` `sync_file` -> `crates/goat2-thread-store/src/syncgroup.rs:42-78` (`fsync`, the
    shared `F_FULLFSYNC`, `Condvar::wait`), plus blob `fsync`s and the SQLite dirty mark.
  - `crates/goat2-host-secrets/src/approval_values.rs:57,135`: a registration or its drop takes the
    publication guard for writing. The guard is writer-preferring, so one pending registration
    queues every other thread's append behind the slowest in-flight `fsync`.
  - Other publish-order waits on async paths: `core/commands/ws_host.rs:400` (`running_items`, per
    WS subscribe), `core/commands/turn_item.rs:20`, `core/host_threads.rs:301,340`,
    `core/actor/accept.rs:753`.

## Plan (P)

Class C4 (durability path, lock order, new dependency edge `goat2-thread-store -> tokio`).

1. `crates/goat2-thread-store/src/blocking.rs` (new, exported): `off_async_workers(work)`. On a
   worker of a multi-thread Tokio runtime it runs `work` under `tokio::task::block_in_place`: the
   worker's core and its queued tasks move to another thread before `work` blocks, so the wait parks
   only the calling task. Anywhere else (plain thread, blocking pool, nested call, current-thread
   runtime) `work` runs as is. `tokio` becomes a dependency of `goat2-thread-store` (workspace
   version, already in `Cargo.lock`).
2. `syncgroup.rs`: `SyncGroup::sync` (every log sync, all platforms) runs inside
   `off_async_workers`, so the `fsync`, `F_FULLFSYNC` and the `Condvar` wait of any store caller
   leave the worker. A test-only hold (`testing::hold_log_syncs`) blocks the sync barrier inside
   that section and counts the callers waiting in it.
3. `host_publish.rs`:
   - `Host::ordered(id, write)`: lock the thread's publish order and run the write inside
     `off_async_workers`. Used by `append_with` (`append`, `append_replay`, `append_durable`),
     `append_if`, `append_timer_wake`, `append_decided`, `append_decided_with_pr_state`, `create`;
     `commit_display_parent` runs whole inside `off_async_workers` (it takes two publish orders).
   - The publication guard covers the redaction only: taken after the publish order, released before
     the store's durable write. Pre-built batches release it before the store call. Decided batches
     take it before the store call (lock order unchanged: publish order -> publication -> store
     write lock -> slot) and release it inside the build closure once the events are redacted, before
     the store writes and syncs them.
   - `goat2_thread_store::lock_off_async_workers(mutex)`: `try_lock` first, else wait inside
     `off_async_workers`. Used by the reader and admin waits listed above and by
     `commit_display_parent`'s move and destination locks (kept in the store crate for the line budget).
4. Ordering and durability proof (unchanged mechanisms): the publish order is still held from the
   redaction through the store write, the sync and the publish, so a thread's batches are written,
   synced and published in lock order. The store still syncs a batch before `append_locked_at`
   returns or notifies subscribers (`write.rs:104-126, 160-166`). Only the thread that waits changes.
5. Why releasing the publication guard before the write keeps the secret guarantee: every event is
   redacted under the guard against one consistent set of live values (registrations and drops
   cannot interleave with it), and `reseal_tool_outputs` still compares the generation under the
   guard. The bytes written and published afterwards are that redacted copy; nothing after the
   redaction reads the live values. (Amended after code review round 2: the plan's claim that a value
   registered after the redaction cannot occur in the batch does not hold for stored MCP credentials,
   so registrations now wait for earlier publications through tickets; see Decisions.)
6. Tests first (they must fail on the baseline):
   - `crates/goat2-thread-store/tests/sync_off_async_workers.rs`: 2-worker runtime, two appends to two
     threads blocked in the held sync barrier, then a third task answers a oneshot within the deadline;
     released, both appends return and their lines are durable and in order.
   - `crates/goat2-host-core/src/core/publish_off_worker_tests.rs`: 2-worker runtime, two
     `Host::append`s queued on a held publish order, a third task answers a oneshot; released, the lines
     land in FIFO order; a registration completes while an append is held inside the sync barrier.
7. Line budget: `crates/goat2-host-core/src` production lines must not grow beyond a few lines
   (ratchet `host-core-src-lines`).

Verifiers: `cargo test --locked -p goat2-thread-store`, targeted `cargo test --locked -p goat2-host-core`
(`core::` publish, seal and attention tests), `cargo fmt --all -- --check`,
`cargo clippy --locked -p goat2-thread-store -p goat2-host-core --all-targets -- -D warnings`,
`node scripts/check-discipline.ts origin/goat2 HEAD`, `node scripts/check-ratchets.ts`.

## Decisions

- `block_in_place` over making `Host::append` async: 36 synchronous call sites (many in sync helpers
  and closures) would have to change, against a near-zero line budget in `goat2-host-core`. A writer
  thread or async FIFO alone does not help a synchronous caller, which still waits for its result.
  `block_in_place` keeps the call synchronous and moves the worker's other tasks to a fresh thread
  while this one waits; per-thread FIFO stays on the existing publish order. (lane L3, inferred)
- The guard is released inside the decided build closure instead of being taken there, because taking
  it under the store's slot lock would add a slot -> publication edge, and `commit_display_parent`'s
  build reads other threads' cards (other slots) under it.
- Plan audit (Codex `gpt-6.1-terra` xhigh, 2026-12-21) returned FAIL with two P1s; resolution:
  1. "A registration can return while a batch redacted before it is still written and published."
     First rebutted (the persisted bytes are the same as on the baseline). Code review round 2 named a
     live exposure that is new: a subscriber attached after `register()` returned would receive the
     held batch live, which the baseline ordering ruled out. Fixed in `goat2-host-secrets`
     (`approval_values.rs` `ApprovalValues::publishing`): every `Host::ordered` write holds a
     publication ticket, counted by the registration generation it started under, from before its
     redaction until its publish ends. `register()` takes the write guard only to make the value live
     and bump the generation, releases it, then waits (off the async workers) until every ticket of an
     older generation has ended. A registration still returns only after every publication redacted
     without its value was written, synced and published (the baseline guarantee), while the
     publication `RwLock` is never held across a sync and a pending registration no longer queues
     other threads' appends behind it (writer preference). The registering caller still waits for the
     in-flight syncs it must follow, as on the baseline.
  2. "`block_in_place` panics in a `LocalSet` on a multi-thread runtime, or with a multi-thread handle
     entered inside a current-thread executor." Valid in general; Tokio offers no public check for that
     state. No production code in the repository uses `LocalSet`/`spawn_local` (`rg` 2026-12-21), and
     the `Handle::enter` sites (`goat2-host-kit/src/net.rs:165`, `goat2-pen-cli/src/verbs/up.rs:437`,
     `goat2-pen-node/src/services/gate.rs:91`) enter runtimes that write no thread store. Documented on
     `off_async_workers`; current-thread runtimes, blocking-pool threads, nested calls and the
     runtime's `block_on` thread are covered by `blocking::tests`.
- `goat2-host-core/src` production lines: +8 by the ratchet's own counter
  (`rustProductionLineCount`), after inlining the write bodies into `Host::ordered` closures, moving
  the lock-wait helper into `goat2-thread-store` and reading the approval values once in
  `redact_approval_events`. `host-core-src-lines` passes at its ceiling.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/host-append-off-tokio-runtime` | lane L3 | this entry, base `2da68aee7d` | see the final commit on the branch (2026-12-21), not merged (coordinator review) |

Commits: `6e0bdfea2a` (appends and log syncs off the workers, guard narrowed), `d65eb93d2f` (lock-wait
helper, host-core line trim), `3c7fc885dd` (contended store locks off the workers, checked admission),
`f0fc0ac31b` (publication tickets), then a test-only commit replacing two 1 ms poll sleeps.

## Verification Proofs

Observed on this lane machine (Linux, 4 cores), 2026-12-21:

- Tests written first and seen failing on the code without the fix:
  - `cargo test -p goat2-thread-store --test sync_off_async_workers` before `SyncGroup::sync` moved off the
    workers: `a_held_log_sync_leaves_the_async_workers_free` FAILED "a task on the runtime could not run
    while two appends waited at the sync barrier"; with the old store `lock()` helper,
    `readers_waiting_for_a_slot_held_across_a_sync_leave_the_async_workers_free` FAILED "a task could not
    run while two readers waited for a slot".
  - `cargo test -p goat2-host-core --lib publish_off_worker_tests` with the baseline `host_publish.rs`:
    `appends_waiting_for_a_publish_order_leave_the_async_workers_free` FAILED "a task could not run while
    two appends waited for the publish order"; the first registration test FAILED "the registration
    waited for another append's disk sync". With the pre-ticket code (`3c7fc885dd`):
    `a_pending_registration_holds_up_no_other_append` FAILED "the registration returned before the held
    append was published". `concurrent_appends_publish_in_order` passes on every version (it guards the
    ordering that must not change).
- Gates on `f0fc0ac31b`: `cargo test --locked -p goat2-thread-store` 56 suites, 481 passed, 0 failed,
  2 ignored; `cargo test --locked -p goat2-host-secrets` 205 passed, 0 failed; `cargo test --locked -p
  goat2-host-core --lib` 688 passed, 0 failed, 1 ignored; `cargo fmt --all -- --check` exit 0; `cargo
  clippy --locked -p goat2-thread-store -p goat2-host-secrets -p goat2-host-core --all-targets -- -D
  warnings` exit 0; `node scripts/check-ratchets.ts` exit 0 (`host-core-src-lines` 91491 / 91495).
  `node scripts/check-discipline.ts origin/goat2 HEAD` flagged the 1 ms poll sleep in the host test; the
  follow-up commit replaces both poll sleeps with `yield_now` (results in the lane report).
- Load: 50 runs each of the host-core publish tests, the thread-store sync tests and the approval values
  tests with `RUST_TEST_THREADS=4` and a busy loop on each of the 4 cores: 0 failures.

NOT RUN: `cargo test --workspace` and the other crates' suites; the goat2-host integration tests
(`crates/goat2-host/tests`); macOS (the `F_FULLFSYNC` group path itself is unchanged, its wait now runs
inside `off_async_workers`); a live Nightly profile after the change; CI.

## Open Gaps

1. Live proof: profile a Nightly host built from this branch under the same load and compare the
   event-loop stall histogram and `__psynch_mutexwait` share with the reported baseline.
2. `off_async_workers` panics in a Tokio `LocalSet` on a multi-thread runtime, or with a multi-thread
   handle entered inside a current-thread executor (Tokio exposes no check). None exists in production
   today; a future store write from such a context must not be added.
3. `block_in_place` costs a blocking-pool handoff per contended store lock and per append; not measured.
   If it shows in profiles, contended waits could spin briefly before moving off the worker.
4. Work outside these paths still blocks on workers where it did before: `attention::flush` after a timer
   wake, store reads that load a log on first touch (`ensure_ready`), and callers of `Store` methods that
   do not lock (or wait) on a contended mutex.
5. Review: the plan audit and two code review rounds (Codex `gpt-6.1-terra` xhigh) ran; the publication
   ticket fix answering round 2's P1 had no third round (AGENTS.md caps review at two rounds). It is part
   of the coordinator's C4 review.
