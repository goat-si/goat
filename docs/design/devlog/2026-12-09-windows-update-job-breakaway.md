# Windows auto-update: Task Scheduler job refuses breakaway (os error 5)

## Goal
A Windows host that runs as its Task Scheduler service task installs a server update and restarts on it.
Before: the update was staged, then the restart failed with "could not start the server update: Access is
denied. (os error 5)" (reported 2026-12-09 on a nightly .2 -> .5 update, Korean console).

## Baseline & Audit Evidence
Baseline `origin/goat2` `b3a2e624ee`.

- Inferred from code: the three detached Windows spawns passed `CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`
  unconditionally: `crates/goat2-host-service/src/service/auto_update.rs:1240` (server updater),
  `auto_update.rs:1485` (`start_detached_command`), `crates/goat2-host-service/src/update/run.rs:397`
  (`LiveUnmanaged::start`) at `b3a2e624ee`.
- Reported: the service task (`InteractiveToken`) runs inside a Task Scheduler Job Object without
  `JOB_OBJECT_LIMIT_BREAKAWAY_OK`; `CreateProcessW` with breakaway then fails with `ERROR_ACCESS_DENIED`.
- Inferred: dropping the flag alone keeps the updater in the service task's job, so `windows.rs` `stop_expected`
  would wait for a task that still counts as running, and `/Run` under `IgnoreNew` would do nothing.

## Decisions
- Host running as a scheduled task (`GOAT2_SERVICE_UNIT` set on Windows): `updater_placement` answers
  `TransientTask`; the updater (and the decommission finalizer) run as a one-shot task in the root task folder
  (`\goat2-auto-update-<pid>-<ms>`), registered with `schtasks /Create /XML` and started with `schtasks /Run`
  (exit codes only), read through the Task Scheduler COM API by numbers (state, `LastTaskResult`, HRESULT),
  removed once over; ended leftovers of the prefix are swept at the next start. Mirrors the Linux transient
  systemd unit. Root folder because a `\GOAT 2` folder an administrator session created may refuse a standard token.
- The task inherits no handles, so `goat2-host --detached-log <file>` points stdout/stderr at the update log
  (`service/windows_console.rs`, moved from `crates/goat2-host/src/service_console.rs`).
- Other detached Windows spawns: `spawn_with_breakaway_fallback` retries without breakaway only on os error 5.
- Task `Hidden` stays false so a leftover task is visible to the person.
- Review round 1 (Grok 4.7, read-only, P1): a ready task's `LastTaskResult` does not prove it ran (a task without a
  trigger may hold `SCHED_S_TASK_NO_VALID_TRIGGERS` 0x41307 before its first start), and an unconfirmed start must
  wait for the updater's deadline. Fixed: "ran" is read from `LastRunTime`, the watcher and the sweep count a task
  as ended only after it ran, and an unconfirmed start is held until past `not_after_ms`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_windows_auto_update_os_error_5` | Windows auto-update fix thread | this fix | see PR |

## Verification Proofs
Recorded in the PR description on its head commit (fmt, clippy, `cargo test -p goat2-host-service`, ratchets,
discipline).

NOT RUN: a live update on a Windows machine (no Windows build host in this lane); Windows cross-clippy locally
(no Windows target installed; the PR's Fast Windows Rust check runs `cargo xwin clippy`).

## Open Gaps
- P2 (review): the one-shot task does not get the host's `service.env` variables (the old child inherited them);
  only the ML-DSA policy travels on argv, as for the Linux transient unit. Next: pass the needed settings on argv.
- P2 (review): `LiveUnmanaged::start` run from inside a one-shot updater task falls back into that task's job on
  os error 5. Reached only for a host no service manager runs, whose updater is not started as a task.
- P2: the decommission finalizer's one-shot task is not removed after the host is uninstalled (nothing sweeps
  after decommission). Next: have the finalizer delete its own task registration when it ends.
- P2: an argument holding `%` (Task Scheduler expands `%VAR%` without an escape) is refused under the service task.
