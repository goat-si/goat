# Thread start: Stop during the pre-run checkpoint, quiet snapshot ref scan

## Goal
Two defects found on a live host:
- A Stop sent while a run's pre-run checkpoint was still working waited behind it in the thread's actor
  (5,275 ms observed). Engine events and steers for that thread waited too.
- The startup snapshot ref cleanup logged `skipping fork snapshot scan` 125 times: once for every deleted historical
  card folder and once for every linked worktree of the same repository, with no folder named in the warning.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 6198134b1d.
- `crates/goat2-host-core/src/core/actor/begin_run.rs`: `before_run_with` (the undo refs, the previous run's seal and
  the baseline, up to the 5 s budget plus the undo ref git work) is awaited inline after `run.started`. The start's stop
  watch (`set_start_hold_pending`) was registered only after it, so `StopThread`
  (`core/commands/execute_2_3.rs`) found no pending start and fell back to `ask(Msg::Stop)`, queued behind `begin_run`.
- `crates/goat2-host-checkpoint/src/checkpoint/capture.rs`: the index metadata read, index copy and timestamp
  updates ran with `std::fs` on async workers.
- `crates/goat2-host-core/src/worktree/wiring.rs` `cleanup_unreferenced_refs`: one `for-each-ref` per collected folder,
  warning on every missing folder and every git failure. The 3-strike breaker counted only folders that did not answer.

## Decisions
- The start's stop watch is registered right after `run.started`, before the checkpoint, and the checkpoint is raced
  against it. On Stop the checkpoint future is dropped. That is the same cancellation the budget timeout already
  performs: git children are `kill_on_drop`, and a run without a reservation has no known start. The start then ends
  as stopped before dispatch, through the existing path. Publishing the run clears the first registration, so a Stop
  it caught is applied again to the second one (`Host::stop_pending_start`).
- The registration holds the engine session in the host's runtime. A start dropped before it clears the registration
  (shutdown drops the actor mid-start) now clears it through a drop guard. Without the guard the earlier registration
  kept the host and its store lock alive after shutdown: `bot::waits::integration_tests` reopened the store and got
  `Locked` (3 tests, found by the full suite).
- The wait for an in-flight revert restore (`wait_while_restoring`, before `run.started`) is unchanged. A run must
  not be written while a restore mutates the folder, and no run exists yet for a Stop to name. Only a person's own
  revert in the same folder holds it.
- The capture runs its filesystem steps on the blocking pool. The temp index guard is shared with each step, so a
  capture dropped mid-copy removes the file after the copy ends.
- The snapshot scan resolves each folder's git common dir first and scans one folder per repository, chosen in path
  order. Missing folders and folders outside a repository are skipped at debug level. Warnings name the folder, and
  after 3 per pass the rest go to debug with one summary line.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_wave_e_actor_stall_worktree_scan_v2 | wave E | actor start, checkpoint capture, snapshot scan | see the PR (2026-12-08) |

## Verification Proofs
- `core::actor::checkpoint_stop_tests::a_stop_during_a_slow_pre_run_checkpoint_answers_without_waiting_for_it` fails on
  the baseline `begin_run.rs` (`Stop waited behind the pre-run checkpoint: Elapsed(())`, 5.56 s) and passes after (0.66 s).
- `checkpoint::capture::io_tests` (4 tests): fail on the baseline (steps ran on the worker thread; a dropped capture
  left `goat-checkpoint-index-*` without the shared guard) and pass after.
- `worktree::wiring::scan_tests` (3 tests): fail on the baseline (`(0, 6)` skips for missing folders, 4 scans of one
  repository, 5 warnings without a folder) and pass after.
- `cargo test -p goat2-host-checkpoint -p goat2-host-core`, clippy `-D warnings` and fmt for both crates: see the PR.
- NOT RUN: macOS and Windows runs; the full workspace tests; the 50-run CPU-load proof of the new tests.

## Open Gaps
- A Stop sent while the start waits for a person's own revert restore in the same folder still waits for that restore.
