# R-FP-7a: five Linux systemd traps in the service manager (2026-12-07)

Lane: `goat2_r_fp_7a_linux_systemd`, base `goat2` `cade727a248`. Corpus `328df8a`, manifest batch 7a (P1 Linux systemd).
Files: `crates/goat2-host-service/src/service/{systemd,auto_update}.rs`, `crates/goat2-host-service/src/host_process.rs`,
`scripts/install-goat2-server.sh` and their tests.

## What was already safe

The unit already used `KillMode=mixed` with fixed, verified kill properties; the server updater already ran in a
transient `systemd-run --user` unit when `XDG_RUNTIME_DIR` pointed at a bus; `host.json` already recorded the host's
group-leader identity (`ps -o lstart= -o comm=`, used by `kill_leftovers`).

## Gaps found and fixed

| Trap | Gap | Fix |
|---|---|---|
| `systemctl-user-needs-runtime-dir` | manager commands and the updater relied on the shell's `XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS`; `USER` was required (unset in cron, wrong after `su`) | `systemd::user_manager_env` fills both from `/run/user/<euid>` (owned by this user, not group/other writable) for `systemctl`/`busctl`/`loginctl`/`systemd-run`; the account name and home come from `getpwuid_r(geteuid())`. The installer exports the same and, on a systemd machine with no user manager, asks logind for lingering and looks again for 10 s before falling back to the keepalive |
| `systemd-service-stop-kills-detached-child` | without a reachable user bus the updater stayed in the service cgroup in its own process group, where the restart it triggers SIGKILLs it; a `systemd-run` the manager refused was still reported as started | `auto_update::updater_placement`: transient unit, process group only outside any `*.service` cgroup (`user@<uid>.service` excepted), else refused (also when `/proc/self/cgroup` is unreadable). The `systemd-run` client exit status is confirmed (15 s; a hang kills it and stops the unit). `KillMode=mixed` stays: engines end with the host by design (documented at `updater_placement`) |
| `pid-reuse-stale-process-identity` | `process_gone` was PID-only in `ensure_host_absent`, the stop path and the update recovery wait | `host_process::{process_identity, process_gone_since, record_gone}`: a live pid whose start time/executable differs from the recorded identity is gone. The update recovery loop reads the identity before the stop (`ManagerRunner::pid_identity`) |
| `systemd-user-unit-directory-manager-environment` | the unit folder came from the CLI's `XDG_CONFIG_HOME`, which the user manager need not share | `resolve_unit_dir` reads the manager's typed `UnitPath` array (busctl JSON, paths with spaces stay whole; GOAT 1 `systemdUnitDirectory.ts` does the same); the shell's folder only when the manager reads it, else the manager's config folder under the home; no manager and a non-default `XDG_CONFIG_HOME` is refused |
| `systemctl-value-unsupported-old-systemd` | 14 `--value` call sites (systemd < 230) | `Context::show`/`linger` and `property_value` parse `KEY=value` (no output = empty, like `--value`; anything else refused); `wait_for_unit_end` too. Because the typed checks need `busctl --json` (240), install/restart/uninstall/update refuse systemd < 240 up front with a clear message (Ubuntu 20.04 = 245, Debian 10 = 241 pass; CentOS 7 = 219 and RHEL 8 = 239 are refused) |

## Audit

Terra (gpt-6.1-terra xhigh) P/A audit: P1 CentOS 7 still unsupported (busctl --json, systemd-run --collect) -> explicit
>= 240 gate; P1 unconfirmed systemd-run handoff -> exit status confirmed; P2 UnitPath flattening -> typed busctl array;
P2 manager-unavailable unit folder -> refused unless default; P2 recovery-loop PID reuse -> identity carried. All taken.

C review round 1 (Terra): P1 a timed-out `systemd-run` returned Err, which releases the caller's hold on new work while
the unit may still come up -> a confirmed refusal (nonzero exit) is Err, a hang kills the client, stops the unit and
returns it to be watched until it reads ended. P2 manager unreachable still trusted the default folder -> the folder is
unknown: `status` reports `installed: null` with `user-manager-unavailable` (the installer's keepalive signal), every
other command is refused. P2 an inherited foreign/stale `XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS` without a safe
replacement survived -> removed (`ManagerEnv` entries set or remove).

C review round 2 (Terra): P1 a stop-then-watch after an unconfirmed handoff can read `inactive` before a delayed start is
processed, and a nonzero client exit does not prove a refusal -> only exit 0 confirms; every other end stops the unit and
the watcher waits for the unit to end, then for the updater's own `--not-after-ms` deadline (past it `goat2-host update`
never stops or restarts a server, `update.rs` `refuse_past_deadline`), then for the unit to end again; new work stays
held until then (logged to `auto-update.log`). P2 every `busctl` failure read as "manager unavailable" -> the manager
is first asked with `systemctl --user show-environment` (systemd 219 answers it); one that answers gets the version gate
and then a `UnitPath` error, never the keepalive signal.

## Verification

- Red before fix: installer test against the old script (keepalive instead of service), `ensure_host_absent` reused-pid
  test against the PID-only check; the systemd fakes now reject `--value` like systemd 219, so every existing
  install/restart/update test exercises the new parsing.
- See the PR for the final command list and results.

NOT RUN: a real systemd 219/239 host; a live `systemd-run` refusal (covered by a fake child); the live lidge service was
never stopped or restarted.

Out of lane: `crates/goat2-host-cli/src/cli/service_cmd.rs` has its own `default_unit_dir` from the CLI environment.
