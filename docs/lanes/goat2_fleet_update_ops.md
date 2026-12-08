# goat2_fleet_update_ops: every machine onto Nightly 20261205.1 (2026-12-05)

Operations lane, no product code (thr_2becc67a718444abb8d5187bf9445c73, run from jun's MacBook Pro). Owner request
2026-12-05 15:17 KST: machines with no threads (cc-13 and others) stayed on `goat2-v0.1.0-nightly.20261204.8` after
Nightly `goat2-v0.1.0-nightly.20261205.1` was published (05:49:44Z, source `3e6d0dcfa68e`). Goal: every machine on
that Nightly now (interrupting work is allowed), and evidence for the auto-updater fix lane `goat2_updater_parity`
(thr_18276a77f8e84689b93789d54e3cb2ee, fix on `goat2_updater_parity@85cf75c6ef1`, in review). Times are UTC.

## Fleet table

`.4.8` = `goat2-v0.1.0-nightly.20261204.8`, `.5.1` = `goat2-v0.1.0-nightly.20261205.1`. "After" is the version GOAT's
`machine.status` reported after the update (07:01Z; mac-studio 07:54Z). `settings.json` is absent on every machine that
was checked, so `automaticServerUpdates` and `automaticRuntimeUpdates` are at their defaults (agents cannot read the
values: access `person`). The "auto-update state" column is `~/.goat2/auto-update.json` read before the manual update.

| Machine | OS | GOAT 2 runs as | Desktop app | Auto-update state before | Threads | Before | After | How |
|---|---|---|---|---|---|---|---|---|
| jun's MacBook Pro | macOS | host started by the GOAT 2 (Nightly) app (no `si.goat.goat2.host` launchd job) | GOAT 2 (Nightly) 0.1.0-nightly.20261205.1 | switches on; up_to_date 06:16Z | 11 | .5.1 | .5.1 | already current |
| desktop-7ita50e (DESKTOP-7ITA50E) | Windows | Task Scheduler task `goat2-host` | GOAT 2 (Nightly) exe ProductVersion 45.5.0 (as read; looks like the Electron version) | switches on; up_to_date 06:35Z; host started 05:55Z, i.e. it updated itself | 3 | .5.1 | .5.1 | already current |
| cc-01 | Linux VM | `keepalive.sh` (setsid, no systemd) | none | failed 06:23Z: server did not come back on .5.1 (launcher already switched) | 0 | .4.8 | .5.1 | task: apply, then kill old pid; keepalive restarted |
| cc-02 | Linux VM | keepalive.sh | none | waiting: OpenCodex Home's settings unreadable, home null | 0 | .4.8 | .5.1 | task: apply + kill |
| cc-03 | Linux VM | keepalive.sh | none | not read; launcher was already .5.1 (auto round installed it) | 1 -> 0 | .4.8 | .5.1 | SSH script |
| cc-04 | Linux VM | keepalive.sh | none | failed 06:23Z: did not come back | 0 | .4.8 | .5.1 | task: apply + kill |
| cc-05 | Linux VM | keepalive.sh | none | failed 06:23Z: did not come back | 0 | .4.8 | .5.1 | task: apply + kill (dev debug host left alone) |
| cc-06 | Linux VM | keepalive.sh | none | failed 06:20Z: did not come back; disk 37 GiB free | 0 | .4.8 | .5.1 | task: apply + kill |
| cc-07 | Linux VM | keepalive.sh | none | failed 06:23Z: did not come back | 0 | .4.8 | .5.1 | task: apply + kill (first detached kill was reaped, rescheduled) |
| cc-08 | Linux VM | keepalive.sh | none | updating since 06:11:15Z (pendingServer set), lastFailure 'Codex: still on 0.173.0' | 0 | .4.8 | .5.1 | task: apply + kill |
| cc-09 | Linux VM | keepalive.sh | none | failed 06:19Z 'Codex: still on 0.167.2'; server step never ran | 0 | .4.8 | .5.1 | SSH script (after 06:35Z hold) |
| cc-10 | Linux VM | keepalive.sh | none | failed 06:20Z: did not come back | 0 | .4.8 | .5.1 | task: apply + kill |
| cc-11 | Linux VM | keepalive.sh | none | updating since 06:24:52Z; launcher switched; new runs held (my task sat queued) | 0 (1 queued) | .4.8 | .5.1 | SSH: kill old pid only |
| cc-12 | Linux VM | keepalive.sh | none | not read; launcher already .5.1; 1 thread input queued | 0 (1 queued) | .4.8 | .5.1 | SSH script |
| cc-13 | Linux VM | keepalive.sh | none | up_to_date 05:31Z, no check until 06:31Z; then staged + switched, host kept running | 0 | .4.8 | .5.1 | SSH script (after 06:50Z hold for the updater lane) |
| cc-14 | Linux VM | keepalive.sh | none | not read | 2 | .4.8 | .5.1 | SSH script, lanes notified |
| cc-15 | Linux VM | keepalive.sh | none | not read | 1 | .4.8 | .5.1 | SSH script, lane notified |
| lidge | Linux | systemd user unit `goat2-host.service` | none | waiting: OpenCodex Home's settings unreadable | 0 | .4.8 | .5.1 | task apply failed (see 3), task re-ran it in a `systemd-run --user` unit |
| macbookair | macOS | launchd `si.goat.goat2.host` | none | waiting: Home settings unreadable; switches false | 0 (+1 subagent) | .4.8 | .5.1 | task apply removed the service (see 4); SSH apply restored it |
| macmini (Desk B) | macOS | launchd `si.goat.goat2.host` | none | waiting: Home settings unreadable; switches false | 0 (Desk B idle) | .4.8 | .5.1 | SSH apply |
| macbookpro2 | macOS | launchd `si.goat.goat2.host` | none | waiting: Home settings unreadable; switches false | 1 (gate, idle at update) | .4.8 | .5.1 | SSH apply, gate notified |
| mac-studio (Desk A) | macOS | launchd `si.goat.goat2.host` | GOAT 2 (Nightly) 0.1.0-nightly.20261204.8; GOAT 2 (Dev) 0.0.10 | waiting: Home settings unreadable; switches false | 1 (Desk A) | .4.8 | .5.1 (07:54Z) | SSH apply after Desk A's train 30 landed (goat2 `26501729fff`), Desk A told and resumed |
| desktop-win (probably DESKTOP-C795OH4) | Windows | unknown | unknown | unknown | - | offline | offline | NOT RUN: offline on Pen; SSH 100.79.88.1:22 timed out |
| travel-mbp | macOS | unknown | unknown | unknown | - | offline | offline | NOT RUN: offline on Pen, no SSH alias |

## How the update was done

GOAT's fleet path could not be used from an agent: GOAT refuses to control its own desktop window (`app_excluded`),
so the Update dialog's fleet update is person-only; no CLI or MCP path sends `fleet_update_apply`; and
`remote_update.status` returned an empty snapshot (no remote update transport configured; the `remote_update.*` tools were removed on 2026-12-08). Every machine was updated
with the documented per-machine command `~/.local/bin/goat2 update apply --yes` (default nightly feed
`https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json`), from a GOAT task on that
machine or over this Mac's existing SSH alias. No binary was copied by hand.

- **Linux VMs under keepalive.sh (cc-01..cc-15):** the apply installs the release and switches the `~/.local/bin`
  launchers, then stops with "No service is installed for this data directory"; the old host keeps running. Killing
  only the pid whose `/proc/<pid>/exe` is the `.4.8` binary lets keepalive.sh (30 s `goat2-host status` loop, then
  `setsid ~/.local/bin/goat2-host serve --data-dir ~/.goat2`) start `.5.1`. Because of setsid the host's parent is
  tini (PID 1), so "parent is keepalive" is the wrong test: check for a `keepalive.sh` process instead.
- **launchd (Macs) and systemd (lidge):** the apply restarts the service itself ("service restarted and launchers
  updated") and must run outside the host's process tree, e.g. over SSH. Run from a GOAT task on the same machine,
  the service stop kills the apply halfway (failures 3 and 4).

## Why automatic updates did not run (evidence for the fix lane)

1. **No restart without a service manager.** On the keepalive VMs the automatic round did install `.5.1` and switch
   the launchers (cc-06 `auto-update.log`: "Installed 20261205.1 ... No service is installed for this data
   directory"), then waited for a server that was never restarted and recorded `failed: GOAT 2 server: did not come
   back on goat2-v0.1.0-nightly.20261205.1 (still goat2-v0.1.0-nightly.20261204.8)` (cc-01, 04, 05, 06, 07, 10 at
   06:20-06:23Z; `failures server@20261205.1: 1`). The fix lane's `update --yes --restart-unmanaged` targets this.
2. **A runtime failure ends the round before the server step.** cc-09 06:19:10Z: `outcome failed, "Codex: still on
   0.167.2"`, `failures local:codex@0.174.0: 1`, `notBefore` 06:29:10Z, `pendingServer null`; most VMs carry
   `codex@0.174.0: 3`. The Codex runtime update never takes on these VMs, and its backoff holds the server update.
3. **Feed read only once an hour after an up-to-date round.** cc-13: last check 05:31:26Z `up_to_date`, release
   published 05:49:44Z, next read 06:31Z (fix lane's observation), so an idle machine waits up to an hour.
4. **OpenCodex Children wait forever for their Home.** cc-02, lidge, macbookair, macmini, macbookpro2 and
   mac-studio: `outcome waiting, "Waiting to read its OpenCodex Home's automatic-update settings"`, `home: null`,
   `servers: false, runtimes: false`. They never try a server update at all.
5. **A stuck server update keeps holding new runs.** cc-11 and cc-08 sat in `outcome updating` with `pendingServer`
   set for 10-25 minutes. On cc-11 a newly dispatched task stayed `queued` (admission waiting 1) until the host was
   restarted, then started at once; cc-12 showed the same waiting admission.
6. **The updater writes no log lines.** `host.diagnostics` and `~/.goat2/logs/host.jsonl` on cc-09 and cc-13 have no
   update entries at all (categories present: host, worktree::wiring, keep_awake, core); `logCategory: auto_update`
   returns nothing. The only trace is `auto-update.json` and, when the server step ran, `auto-update.log`.
7. Windows (desktop-7ita50e, Task Scheduler) updated itself at 05:55Z: the restart path works where a supervisor
   relaunches the binary.

## Failures during this pass

1. cc-01, 02, 04, 06, 08 (first tasks): the apply worked; the task refused to kill the host because its parent was
   tini, not keepalive (setsid). A follow-up task found keepalive.sh running on all five, killed the old pid, and
   each came back on `.5.1`.
2. cc-07: a detached `setsid nohup sh -c 'sleep 45; kill <pid>' &` started from the agent's exec session was reaped
   when that session closed and never fired; rescheduled in a persistent session, then it worked.
3. lidge: the apply ran inside `goat2-host.service`'s cgroup. It extracted `.5.1` (06:27:53Z), then the service stop
   at 06:27:56Z killed it before it switched the launchers and the unit; systemd restarted the `.4.8` binary
   (NRestarts=1). Re-run in a transient `systemd-run --user` unit: `.5.1` from 06:33Z.
4. macbookair: the apply, run from a task under the launchd host, stopped the service and was killed with it before
   reinstalling: `si.goat.goat2.host` disappeared from `launchctl list` and the host was down ("the remote refused
   the connection") from 06:27:30Z. Re-running `goat2 update apply --yes` over SSH restored the service on `.5.1`
   (06:33Z). The automatic updater's detached `goat2-host update --yes` may hit the same thing on launchd/systemd
   hosts if it stays in the host's process group or cgroup: worth a test in the fix lane.

## Lanes interrupted and resumed

Each lane on a machine with work got a notice before its host restarted and `resume` afterwards when it had stopped.

- cc-14 `thr_742693744f27457faa04826b41154088` (heavy gate): interrupted mid base-widget check; `resume` sent; it reran
  and finished its report (06:38Z).
- cc-14 `thr_7e6531f0865042029ed3f88872d23678` (goat2_win_code_mode_probe): notified; it had already reached READY, no
  resume needed.
- cc-15 `thr_67ad00ee14b343a7a6e01aa0f8a4c6ee` (goat2_fleet_scale_100): notified; it kept running after the restart.
- macbookpro2 `thr_274c07741cd347d5a879457ae03df026` (macOS clippy/forge gate): notified; it was idle with its checks
  done.
- mac-studio Desk A `thr_9f2b03b53dda496a97c9a54ef4ff5644`: held train 31 after train 30 landed; host updated; three
  train-31 subagent builds paused by the restart; `resume` sent at 07:55Z.
- cc-12 `thr_079b96c82fca405a8d8e0434a9cb90e2` (train 29 precheck replay): was finished, with one queued input held
  by the stuck update; not interrupted.

## Left for the owner

- mac-studio still has the GOAT 2 (Nightly) desktop app 0.1.0-nightly.20261204.8; desktop apps update through the
  app's own updater, which agents cannot drive. desktop-7ita50e's app version read as 45.5.0 (needs a look in the app).
- desktop-win (probably DESKTOP-C795OH4) and travel-mbp are offline; update them when they are back.
- Until a build with the `goat2_updater_parity` fix is everywhere, the next Nightly will stall the same way on the
  keepalive VMs and the OpenCodex Children; the same manual pass (or the fixed build) is needed.

## NOT RUN

- desktop-win / DESKTOP-C795OH4 and travel-mbp: offline, not updated, not inventoried.
- Desktop app updates (mac-studio app 0.1.0-nightly.20261204.8).
- Auto-update state not captured before the update on cc-03, cc-12, cc-14, cc-15.
- No runtime (Codex CLI) updates were attempted; the `codex@0.174.0` failures remain.
