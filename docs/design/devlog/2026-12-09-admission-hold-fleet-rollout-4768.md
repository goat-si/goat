# Admission hold deadlock, admission TOCTOU, fleet rollout and update journal (#4768)

## Goal
A host never stays closed to new runs because a server updater's end could not be confirmed; every path that
starts work or stops the host respects an update hold; a Hub restart no longer drops the Child server updates a
person asked for; a staged server release is activated without a second download; launcher switches and
unmanaged restarts roll back whole; old server versions and stale staging folders are collected.

## Baseline & Audit Evidence
Baseline `origin/goat2` b7d7708e915 (includes #4782, #4784, #4785). Inferred from reading code at that commit:

1. `crates/goat2-host-service/src/service/auto_update.rs:988-1001` `hold_until_updater_ends` parks on
   `std::future::pending` when the watcher's sender is dropped or the host reads stopping: the admission hold and
   the `SERVER_UPDATER` claim (`:1155`) are kept until the process exits.
2. Watchers with no wall-clock ceiling: `wait_for_child_exit` (`:1447`), `wait_for_unit_end` (`:1486`, a failing
   `systemctl` retries forever), the Windows task loop (`:1375-1384`, `task_end` Err retries forever).
3. `user_bus_env` (`:1111`) only checks that `$XDG_RUNTIME_DIR/bus` exists: on WSL2/containers with a bus and no
   systemd user manager it picks the transient unit, `systemd-run` fails, and (2) never ends.
4. `in_service_cgroup` (`:1087`) refuses on any `.service` ancestor (`sshd.service`, `docker.service`), although the
   updater only dies when its own host's unit stops.
5. `systemd-run` gets no `StandardOutput`/`StandardError` for the unit and no proxy/CA variables (`:1291-1297`).
6. Windows: an unconfirmed `schtasks /Run` whose task reads NotStarted holds admission to the 45 min deadline
   (`windows_detached.rs:519-525`) although the task can be disabled and proven never started.
7. `crates/goat2-host-core/src/auto_update.rs:123-128` `hold_new_work` reads idle without admitted engine starts
   (`Host::admitted_starts`, `core/host_lifecycle.rs:235`).
8. `crates/goat2-host-core/src/lifecycle.rs:290-314` `/lifecycle/stop-if-idle` reads `busy_threads` with admission
   open: a run admitted between the read and `shutting_down` is cut by the stop.
9. `fleet_updater/members.rs:533` takes no admission hold for a forced or automatic apply; a forced local server
   apply admits new runs through the 15 s `REPLY_HANDOFF` (`live_backend.rs:770`) before the updater stops them.
10. `fleet_updater.rs:1217-1250`: with a restarting Hub every Child server is Skipped and nothing remembers them.
11. `live_backend.rs:298-330,349-400`: the dialog stages with `--stage-only`, then the detached `update --yes`
    downloads and verifies the whole archive again (can fail offline after `Updated` was reported).
12. `crates/goat2-fleet/src/auto_update.rs:250-256`: a Child's server never waits for its Home's server.
13. `update/publish.rs:320-351` (unix) and the Windows shim loop switch `goat2-host`, `goat2`, `goat2-pen` one by
    one with no reverse rollback; `update/run.rs:35-90` keeps launchers on the new version when the unmanaged
    restart fails and the previous binary is started again.
14. `versions/` is never collected (no old-version or stale staging GC).
15. `service/auto_update.rs:743` confirms a replacement by exact string; `:202-213` writes the record without fsync.

Checked and kept (by design, with reason): a parked run taking its slot back (`sched.rs:442`, `acquire_resume`) is
running work already counted busy, so holding it would deadlock a parent on its own child; runs queued under a
hold (`sched.waiting`) are not running and start when the hold drops; the server Hub of a dialog apply is the
machine running the dialog (`is_local`), because that machine's restart is what ends the apply's orchestration.
Remote placement (`control/machine.rs:1000`) admits onto this machine, but the run it creates still queues behind
`sched.held` here, so no turn starts under a hold.

## Decisions
Plan audit (Terra xhigh, round 1) found five P1s; each was folded as follows (this lane, 2026-12-09):
- A timer alone cannot make releasing admission safe (a paused updater may pass its deadline check and stop
  the server later). Added an **update fence** (`service/updater_fence.rs`): `<dataDir>/server-update-<gen>.fence`
  created exclusively; the updater commits right before any stop or restart (`update --fence-file`,
  `update/run.rs` `commit_to_restart`), the host revokes when it stops waiting. Exactly one side wins. An
  unconfirmed systemd unit or Windows task is revoked at once; a confirmed one at its `--not-after-ms`; an
  updater that committed first gets `UPDATER_GRACE` (15 min), then admission reopens with a warning.
- `SERVER_UPDATER` is a generation lease with an expiry (`not_after + grace`): an old watcher never releases a
  newer claim, and a lost watcher never keeps it.
- Rollout journal: written before the detached updater starts, per-Child progress, each Child marked done only
  on a final outcome (updated, current, failed), retried every 5 min through the dialog's own apply (same apply
  lock and Hub-before-Children checks), dropped after 6 h or when the Hub came back on its old version.
- Staged activation: no digest marker. `--stage-only` keeps the downloaded archive with its signed
  `SHA256SUMS`, `.sig` and ML-DSA signature (`versions/.kept-<v>/`); the detached updater runs the existing
  verified `--archive` path offline (whole-tree idempotent publish).
- Activation journal (`versions/.activation.json`, flushed) before any launcher change; recovered by the next
  `update`: restore when no server was restarted yet, complete when it was. GC protects launcher targets, the
  pre-switch launchers, this process, the new target and every version a GOAT systemd unit or LaunchAgent
  names; keeps the newest 3; Windows keeps all versions (task definitions are not readable).
- cgroup: no name allowlist. Refused unless this process is in no service, or the innermost service's
  `MainPID` is known and is not this process; `goat2*` units always refused.
- Home-first server (P2 in the audit, an issue criterion): a Child's server waits only while its Home is known
  to run an older server **and** updates its own server automatically, at most 6 h; an unknown Home never
  holds it. This keeps the 2026-12-07 fix (five idle Children wedged waiting for an unreadable Home).
- Owner directive relayed 2026-12-09 by the origin thread: new subagents (the C-Gate) use codex / xai/grok-4.7
  xhigh instead of Terra.

- C-Gate round 1 (codex / xai/grok-4.7 xhigh) found one P0, three P1s and a P2; all fixed: a unit systemd does
  not know (`LoadState=not-found`, exit 0) is no end unless it was confirmed or seen loaded; a revoked fence
  stays on disk unless the updater was seen to end (old ones swept after 7 days); fence names carry pid and
  time (generations restart per process); a rollout Child is retried until 3 failed answers, and a Hub still on
  its old version keeps the rollout pending until it expires; the unmanaged restart turns its journal to
  Complete right before the old server is stopped; a unit whose main process is this host's direct parent
  (a wrapper shell) is Bound.

## Built (commits on this branch)
- S1 `service/updater_fence.rs`, `service/auto_update.rs`: bounded hold (`hold_until_updater_ends` never parks
  forever), bounded child/unit/task watchers (`poll_until`), lease, fence, `user_bus_env` requires
  `systemctl --user show-environment`, `systemd-run -p StandardOutput/StandardError=append:<log>` and
  `--setenv=NAME` (names only, no values on a command line) for proxy/CA/release variables.
- S2 host-core: `work_in_flight` (busy threads, runs, admitted starts) for the idle hold;
  `stop_if_idle_fenced` closes admission before it reads idle and keeps it closed after an accepted stop;
  `ActivityReader::hold_local_now` closes admission under a forced apply.
- S3 `fleet_updater/rollout.rs`, `live_backend.rs`, `goat2-fleet`: rollout journal and resume loop (started
  with the auto-update loop, aborted with it), kept-release activation, bounded Home-first server.
- S4 `update/activation.rs`, `update/run.rs`, `update/release.rs`: journal, whole launcher rollback on a
  partial switch and on a failed unmanaged restart, GC, kept release, archive version check; SemVer `>=`
  settle and flushed `auto-update.json`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/ed16e9e0 | this lane | #4768 | base b7d7708e915 |

## Verification Proofs
On this branch (Linux, lane machine), after the last commit:
- `cargo test -p goat2-fleet -p goat2-host-service -p goat2-host-core` -> 103 / 568 / 1467 passed, 0 failed
  (1 and 3 ignored, unchanged from base).
- `cargo clippy -p goat2-fleet -p goat2-host-service -p goat2-host-core --all-targets -- -D warnings` -> clean.
- `cargo fmt --all -- --check` -> 0. `pnpm check:ratchets` -> no regression (os-side-effect-apis 0/0 after
  routing LaunchAgents through `service::launchd::agents_dir`). `python3 scripts/v1-lift.py --check` -> 0
  problems. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Red-first (fails on the old code, passes now): `a_forced_apply_still_closes_admission_while_this_machines_rows_run`,
  `a_server_that_comes_back_newer_than_its_target_is_confirmed`; the old
  `admission_stays_closed_until_the_detached_updater_ends` asserted the wedge (lost watcher held forever) and now
  asserts release at the bound. New behaviour without an old counterpart: fence/lease/watch tests
  (`service/updater_fence_tests.rs`), activation crash tests (`update/activation_tests.rs`), offline kept-release
  activation (`update/tests/release_tests.rs`), rollout resume (`fleet_updater/tests.rs`), stop-if-idle
  (`lifecycle.rs`), Home-first policy (`goat2-fleet`).
NOT RUN: macOS and Windows builds and tests (only the Linux target is installed here; cfg-gated changes are the
`launchd.rs` import and the Windows launcher restore branch); a live updater run against a real systemd user
manager, launchd or Task Scheduler; 50-run load proof (no new test arms a deadline on a fake child's start).

## Open Gaps
1. Post-boot crash-loop rollback for the server and Desktop (boot counter in the service start path): separate
   issue.
2. Desktop `updateInstallRecord.ts` atomic write; launchd/systemd unit-file `sync_all`; `.install.*` leftovers
   from `scripts/install-goat2-server.sh`.
3. Remote placement onto a held machine still queues behind `sched.held` there (no turn starts); publishing the
   hold in host status so placement can pick another machine is a contract change for a follow-up.
4. Unfinished rollout Children are logged when dropped; showing them in the Update dialog needs a contract field.
