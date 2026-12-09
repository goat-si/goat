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

## Plan (slices, red-first)
S1 P0 bounded hold and claim (`service/auto_update.rs`, `windows_detached.rs`)
- `UPDATER_GRACE` (15 min) past `--not-after-ms`: the updater never begins a stop or restart past its deadline
  (`update/run.rs` `refuse_past_deadline`), and grace covers a restart begun just before it.
- `UpdaterWatch` carries `release_after_ms`; `hold_until_updater_ends` releases on a confirmed end (host not
  stopping) or at that ceiling, whatever the watcher did. No `pending`.
- `SERVER_UPDATER` becomes a lease (unix-ms expiry): released on a confirmed end, expires at the ceiling, so a lost
  or panicked watcher cannot keep it; `server_updater_running` reads expiry.
- Child, unit and task watchers take the ceiling and return unconfirmed when it passes.
- `user_bus_env` also needs `systemctl --user show-environment` to answer (bounded).
- `in_service_cgroup` reads the innermost `.service` and does not refuse known foreign daemons that only host
  sessions or containers (`sshd`, `ssh`, `docker`, `containerd`, `cron`, `crond`).
- `systemd-run` gets `-p StandardOutput=append:<log> -p StandardError=append:<log>` and `--setenv` for proxy/CA
  variables present in this process.
- Windows: an unconfirmed task that reads NotStarted is disabled, read again, and released when still NotStarted.
S2 P1 admission (`host-core`)
- `hold_new_work` idle = `busy_threads == 0 && sched.running == 0 && admitted_starts == 0`.
- `stop-if-idle`: close admission, then read idle (busy threads, running, admitted starts); an accepted stop keeps
  admission closed until the process exits; a refused stop reopens it.
- Fleet apply: a forced (person) apply that reaches this machine takes an admission hold without the idle
  condition (`ActivityReader::hold_local_now`), kept through settling like the idle one.
S3 P1 fleet (`fleet_updater.rs`, `live_backend.rs`, `goat2-fleet`, `update/`)
- Rollout journal `<dataDir>/fleet-rollout.json` (atomic, fsync): written when Child servers are skipped because
  this Hub restarts onto version V; on host start, when this server now runs >= V and the journal is younger than
  the updater ceiling, it is removed first (at most once) and those Child servers are applied with the original
  gate; otherwise removed and logged.
- `update --staged`: activate `versions/<V>` that `--stage-only` published, verified by the host binary digest
  recorded in `versions/.goat2-staged-<V>.json` at stage time; the dialog's detached updater uses it.
- `HomeView.server_version`: a Child's server waits while its Home's server is known older than the target
  (unknown Home server version does not hold: GOAT 1 updates servers independently).
S4 P1/P2 journal and GC (`update/`)
- Launcher snapshot before a switch; a failed switch restores every launcher already switched (unix + Windows);
  a failed unmanaged restart restores the launchers too.
- GC after a successful switch: stale `.update.*`/staging folders older than 1 h, and versions beyond the newest 3,
  never the target, the previous launcher target, or this process's own folder.
- SemVer `>=` in `settle_pending_server`; fsync in the record's save.

Out of this slice (reason): post-boot crash-loop rollback for server and Desktop (needs a boot counter in the
service start path and the Desktop app; separate issue), Desktop `updateInstallRecord.ts` atomic write, `.install.*`
leftovers from `scripts/install-goat2-server.sh`, launchd/systemd unit-file fsync.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/ed16e9e0 | this lane | #4768 | base b7d7708e915 |

## Verification Proofs
Pending.

## Open Gaps
See "Out of this slice".
