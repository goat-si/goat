# Rust host deflake batch (2026-12-07)

## Goal

Four Rust host tests recorded as flaky in landing gates pass deterministically under load, with
each root cause fixed where it lives (production or test) and no assertion weakened:

1. `crates/goat2-host-core/src/worktree/host_tests.rs`
   `peer_removal_refuses_missing_corrupt_and_replaced_records_without_receipt`
2. `crates/goat2-host/tests/checkpoints_e2e.rs`
   `a_run_cut_off_by_a_host_restart_never_reads_as_the_previous_turn`
3. `crates/goat2-host/tests/memory_tools.rs`
   `server_side_ceilings_disabled_toggle_and_thread_isolation_enforced`
4. `crates/goat2-host/tests/pr_card_state.rs`
   `progress_wake_preserves_background_wake_flag_across_host_restart_before_run_start`

## Baseline & Audit Evidence

Baseline `origin/goat2` 834e92c521. The gate panic lines were not archived (reported by the
origin thread), so every cause below comes from a fresh reproduction or from reading code.
Load harness (observed): one busy loop per core, `RUST_TEST_THREADS=4`, one test binary at a
time (cores/4 = 1 on a 4-core Linux lane VM), the target's sibling tests running alongside;
optional loop that creates and removes folders in `/tmp` (inode churn).

- **checkpoints_e2e restart (observed 3/30 and 5/20 red).** The second
  `start_with_engine` on the same data dir failed `AlreadyRunning { holder: None }` after
  `Running::shutdown` returned. `server::start_inner` called `LaneAStore::open` on the task
  thread; `Store::open` waits up to `LOCK_WAIT` (1 s) for a held lock by polling with
  `std::thread::sleep` (`crates/goat2-thread-store/src/store.rs` at 834e92c521, "A lock that
  goes away within LOCK_WAIT"). The previous in-process host lets go of the lock only when its
  last `Host` clone drops, and some clones live in tasks that outlive shutdown: axum 0.8.9
  spawns a task per connection (`serve/mod.rs:389`) and per WebSocket upgrade
  (`extract/ws.rs:359`), which `server.abort()` does not end. On a current-thread runtime
  (`#[tokio::test]`) those tasks cannot run while the open sleeps the thread, so the wait
  always ran out. A probe that dropped the client socket without a close handshake held the lock
  for more than 30 s while it polled synchronously (observed 2/20). Production restarts are a
  new process, so the bug shows in in-process restarts (tests; several other host tests
  already retry `AlreadyRunning` for 30 s for this reason).
- **pr_card_state restart (observed 30/30 green before).** `start_ws_host` opens the store
  with the same synchronous wait right after phase 1 aborts its server and shuts its host down:
  the same starvation shape (inferred from code), no red run seen here.
- **worktree peer removal (observed 1/10 full-binary runs red; 30/30 and 30/30 with churn when
  only the worktree module runs).** Failure at the "replaced" step: removing a worktree that was
  removed and added again at the same path succeeded. The peer path is gated only by
  `managed_record::owns`, whose identity was (device, folder inode, git admin dir). Git names
  the admin dir after the folder, so for the same path only the inode differs, and ext4 hands
  the freed inode out again: a remove/add loop got the same inode 31/100 times with folder churn
  running (0/40 without). A recycled inode made the replacement look like GOAT's own folder, so
  GOAT removed a folder it did not create. Production bug in a deletion guard.
- **memory_tools ceilings (observed 30/30, then 50/50 green).** No race found by reading: the
  caller is found by polling readiness (`memory_tools.rs` `live_caller`), and the only bounded
  waits are the 5 s send fence pauses, which only brief fake-engine sends hold. Not changed.

## Decisions

- Production fix in `start_inner` (`crates/goat2-host/src/server.rs`): wait for a held lock
  on the runtime with the new `goat2_thread_store::Store::lock_held` probe and async sleeps up
  to `LOCK_WAIT`, then open the store on the task thread as before. A first version opened on
  `spawn_blocking`; review r1 found a P1 (a start dropped during that open left it detached:
  it settled the previous host's active runs and their `StartupReport` was lost), so the open
  stays attached and only the wait, which holds nothing, can be cancelled.
- `pr_card_state` `start_ws_host` opens the store on the blocking pool (test helper, never
  cancelled).
- Managed worktree identity gains `bornNs` (folder birth time, `Metadata::created`). A
  recorded birth time must match; records written before it match on the other fields, so
  existing worktrees stay GOAT's. Older hosts ignore the field.
- No change to `memory_tools`: 50/50 under load, no race found.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_deflake_host_batch_1207 | Rust host deflake lane | the fixes above | 9260340be1 (2026-12-07), landing pending |

## Verification Proofs

All on 9260340be1 unless named; load = one busy loop per core, `RUST_TEST_THREADS=4`, one
binary at a time, the target's sibling tests alongside (observed).

| Test | Before (834e92c521) | After (9260340be1) |
|---|---|---|
| checkpoints_e2e `a_run_cut_off_by_a_host_restart_...` (whole binary) | 27/30 green | 50/50 green |
| pr_card_state `progress_wake_preserves_background_wake_...` (whole binary) | 30/30 green | 50/50 green |
| memory_tools `server_side_ceilings_...` (whole binary, unchanged) | 30/30 green | 50/50 green |
| host_tests `peer_removal_refuses_...`, `worktree::host_tests` + folder churn | 30/30 green | 50/50 green |
| host_tests `peer_removal_refuses_...`, whole `goat2-host-core` lib binary | 9/10 green | 10/10 green |

Regression tests, each observed red on the code it guards against and green now:

- `server::tests::a_restart_waits_for_a_runtime_task_that_drops_the_previous_host`: red on
  834e92c521 (`AlreadyRunning { holder: None }` after 1.17 s).
- `server::tests::a_start_dropped_while_it_waits_for_the_lock_leaves_the_settling_to_the_next_open`:
  red with the r1 `spawn_blocking` open (`settled: []`).
- `worktree::managed_record::tests::a_folder_with_the_recorded_inode_but_another_birth_time_is_not_owned`:
  red with matching that ignores birth time.

Gates on 9260340be1: `cargo fmt --all` no change; `cargo clippy -p goat2-thread-store -p
goat2-host-core -p goat2-host --all-targets` no warnings; `cargo test -p goat2-thread-store -p
goat2-host-core -p goat2-host` 2999 passed, 0 failed, 9 ignored.

Review: gpt-6.1-terra xhigh r1 CHANGES (P1 detached open on a dropped start; P2 test needed fs
birth times; P2 legacy-record limit), both fixed in 9260340be1; r2 APPROVE @ 9260340be1 (P2s in
Open Gaps).

NOT RUN: macOS and Windows runs of these tests (the identity change reads birth times through
`Metadata::created` on every unix; Windows keeps no managed identity); the Dev gate's full
workspace run beyond the landing gate.

## Open Gaps

- P2 (review): records written before `bornNs`, file systems that keep no birth time, and a
  downgrade to an older host that rewrites `managed.json` without the field keep the old
  inode-reuse risk for those records.
- P2 (review): a holder that takes the lock between `lock_held` and `Store::open`, or a probe
  error, still meets `Store::open`'s synchronous wait; a real second host is now refused after
  up to about 2 s instead of 1 s.
- Other host tests still retry `AlreadyRunning` for 30 s on restart (`end_to_end`,
  `control_cli`, `code_mode`, `snooze_settings`); with this fix the retries should no longer
  be needed, left as they are.
