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
   - `wait_publish_order(order)`: `try_lock` first, else wait inside `off_async_workers`. Used by the
     reader and admin waits listed above.
4. Ordering and durability proof (unchanged mechanisms): the publish order is still held from the
   redaction through the store write, the sync and the publish, so a thread's batches are written,
   synced and published in lock order. The store still syncs a batch before `append_locked_at`
   returns or notifies subscribers (`write.rs:104-126, 160-166`). Only the thread that waits changes.
5. Why releasing the publication guard before the write keeps the secret guarantee: every event is
   redacted under the guard against one consistent set of live values (registrations and drops
   cannot interleave with it), and `reseal_tool_outputs` still compares the generation under the
   guard. The bytes written and published afterwards are that redacted copy; nothing after the
   redaction reads the live values. A value registered after the redaction cannot occur in the batch,
   because a value is handed out only after its registration returns.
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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/host-append-off-tokio-runtime` | lane L3 | this entry | (pending) |

## Verification Proofs

(pending)

## Open Gaps

(pending)
