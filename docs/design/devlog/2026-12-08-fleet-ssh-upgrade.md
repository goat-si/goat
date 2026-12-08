# Fleet SSH server upgrade

## Goal

Upgrading Pen-connected remote hosts from the fleet updater (`apply_server_update` -> `prepare_host_with_config`)
leaves every host running the new version, on macOS (launchd), Linux with a systemd user manager, Linux without one
(installer keepalive) and Windows, and reports a real failure with its exit code instead of a false one.

## Baseline and audit evidence

- Baseline `origin/goat2` `ce998517d2`.
- Reported (owner, 2026-12-08): upgrading six Pen-connected hosts to `20261208.1` failed on all four macOS hosts at
  Install (`loaded service would change; refusing --no-start replacement`), on one Linux host at ServiceStart with
  `goat2-pen pipe: closed 1006 ... Broken pipe` although that host then ran the new version, and on one Linux container
  host at ServiceStart with `cannot reach the systemd user manager`.
- Inferred from code at the baseline:
  - `scripts/install-goat2-server.sh:530` registers with `service install --no-start`; `launchd.rs:1177-1186` refuses
    `--no-start` whenever a loaded job would get a new stable copy, which every upgrade of a managed install stages.
  - `host_prepare.rs:770-776` then ran `service restart` on upgrades. On launchd (`launchd.rs:1203-1212`) and Windows
    (`windows.rs:641-645`) restart only restarts the copy or junction the service already runs; Windows'
    `install --no-start` keeps the old version with a warning. Only `service install` (no `--no-start`) switches.
  - The remote health check reported the launcher's `goat2-host version`, which the installer had already switched, so a
    host still running the old binary passed HealthWait with the new version.
  - Restarting goat2-host ends the Pen 2 node it supervises, which carries the `goat2-pen-<host>` SSH session, so the
    synchronous restart could never answer over that route.
  - `systemd.rs` already points `systemctl --user` at `/run/user/<uid>` when SSH sets no `XDG_RUNTIME_DIR`
    (`user_manager_env`, applied to every manager command); the container host has no user manager at all and runs
    the installer's keepalive, which `service restart` cannot reach.

## Decisions

- The launchd `--no-start` refusal stays: it protects callers that asked not to interrupt a running job. The caller
  changes instead. An upgrade runs the installer with `--no-service` (`-NoService` on Windows), then Stage 5b runs one
  activation (`crates/goat2-host-service/src/ssh/host_prepare_upgrade.rs`): the new launcher's `service install`, or on
  Linux without a user manager, `goat2-host stop` when a keepalive for this data folder runs (it starts the new
  launcher), else an error naming what to do.
- On POSIX the activation runs detached (`nohup`, `setsid` where present) and writes its exit code and output to
  `~/.local/share/goat2-host/activation/<run id>`. An SSH failure that may be the restart closing the route
  (unreachable or timed out) continues to HealthWait and then reads that result; a recorded non-zero exit fails the
  update at ServiceStart. A non-zero exit seen in the session fails at once.
- HealthWait of an upgrade requires the version in the running server's `/health` body to equal the installed
  launcher's. A body without a version (older build) is taken as before.
- The installer run by hand on macOS reports that the running service keeps its version and prints the
  `service install` command, instead of exiting 1 after installing.
- Health wait: default 60 s, fleet remote update 75 s (keepalive interval 30 s).

## Verification

- Red first (`ca0be6f5f9`): 7 of 8 new `upgrade_tests` failed on the baseline code, with the reported messages
  (`cannot reach the systemd user manager`, `Broken pipe`, no `--no-service`, old version still running). The
  installer test failed with `refusing --no-start replacement` / `service install failed (exit 1)` before the
  installer change.
- The tests run the real activation, result and health shell locally against a fake goat2-host, uname and flock in a
  scratch HOME, and a real local HTTP `/health`.
- `cargo test -p goat2-host-service`, `cargo clippy -p goat2-host-service --all-targets -- -D warnings`,
  `bash scripts/test-install-goat2-server.sh`, `pnpm run check:ratchets` and `node scripts/check-discipline.ts` passed
  (counts in the lane report).

## Review round 1 (Terra xhigh, REQUEST_CHANGES on 3c1da66cf1)

- P1 versionless health: an upgrade now needs both the /health running version and the launcher version, equal.
- P1 unproved success after a closed session: the activation's receipt is kept until GOAT reads it (the waiter no
  longer deletes it); after a closed session only a receipt with exit code 0 passes. Missing, unfinished or
  unreadable receipts and Windows (no receipt) fail at ServiceStart naming the case. The teardown test now hangs up
  the session's process group while the restart is in progress.
- P2 budget: the fleet remote update config is `remote_update_prepare_config()` with a worst case of 296 s, checked
  against `FleetUpdaterConfig::apply_timeout` by a test.
- Red first: the round-1 tests failed on 3c1da66cf1 (4 failures), then passed; the upgrade tests passed 20
  repeated runs.

NOT RUN: a live upgrade of the six hosts; Linux and Windows runs of the crate tests (macOS only); real `flock`/`setsid`
and logind `KillUserProcesses=yes` behaviour on a Linux host; Windows activation surviving a Pen route drop (it runs
in the session; the health wait then decides).
