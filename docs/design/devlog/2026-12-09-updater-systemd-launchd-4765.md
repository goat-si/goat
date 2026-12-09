# Updater: systemd 240-255 and launchd 13-15 service lifecycle (#4765)

## Goal
`goat2-host service install|status|restart|uninstall`, `goat2-host update` and the remote SSH upgrade work on every
supported manager: systemd 240+ (Debian 10/11, Ubuntu 20.04/22.04/24.04) and macOS 13-15+, migrate S4b systemd units,
do not race `Restart=always`/`RestartSec=5` during an update, keep the service's saved `PATH` and `--port` across a
remote upgrade, roll a failed remote upgrade back, and recognise every shipped plist generation.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e3ba18d2d3` (2026-12-09). Issue #4765 read in full (REST).

Observed now (Linux lane machine, systemd 255):
- `busctl --user --json=short call org.freedesktop.systemd1 <unit> org.freedesktop.DBus.Properties GetAll s
  org.freedesktop.systemd1.Service` returns one `a{sv}` dict of typed variants (`RestartUSec` t 5000000, `KillSignal`
  i 15, `SendSIGKILL` b true, `StandardOutput` s "append", arrays typed). Absent properties are simply missing.
- A transient unit without `RestartKillSignal=` reports `RestartKillSignal` 15 on 255 (the getter falls back to
  `KillSignal`); the issue's "everywhere" for finding 1b is not reproduced on 255. Older managers are modelled, not run.
- The live service unit on the lane machine carries a minimal system `PATH` (no per-user bin folders): consistent with
  finding 4.

Inferred from code (pinned `e3ba18d2d3`):
- `crates/goat2-host-service/src/service/systemd/context.rs:6-69,372-437`: every property is required on every
  version; `ExecStartEx` (243) is required in `verify_loaded_values`; ~33 `busctl get-property` + `systemctl show` +
  `getent` per verification.
- `systemd/update.rs:212-219`: `verify_fragment` (2 calls) + `verify_loaded_values` (~36 calls) + `require_idle`
  between `stop_host()` and `systemctl --user stop`.
- `launchd.rs:627-632,848-852,1003`: `launchctl bootout --wait` everywhere.
- `launchd.rs:357-430`: ownership = exact JSON equality with two renders; `launchd.rs:1177-1186` refuses a
  `--no-start` reinstall whose only difference is the caller's `PATH`; `launchd.rs:1196` commits the stable copy
  before bootstrap with no rollback.
- `crates/goat2-host-service/src/ssh/host_prepare_upgrade.rs:24-32`: the activation runs `service install` from a
  bare SSH `sh -c` (caller `PATH`, port 0).
- Shipped plist generations (git history): S7 render (= `render_plist_previous`) and the allocator render (#4356).

D-Bus property first-appearance versions used for gating (observed now: string search of the tagged systemd sources
`src/core/dbus-{service,execute,kill,cgroup}.c` for v240..v251; man-page directive dates differ and are not used):
ExecCondition, ExecStartPreEx, ExecStartEx, ExecStartPostEx, OOMPolicy 243; ExecConditionEx, ExecReloadEx, ExecStopEx,
ExecStopPostEx, RestartKillSignal 244; RootHash, RootHashPath, RootHashSignature, RootHashSignaturePath, RootVerity 246;
RootImageOptions, MountImages 247; ExecPaths, NoExecPaths, ManagedOOMPreference, ExtensionImages 248; ExecSearchPath 250;
ExtensionDirectories 251. Every other checked property is present in v240.

## Plan
1. systemd verification (context.rs): one `busctl ... GetAll s org.freedesktop.systemd1.Service` per verification;
   typed expected values for scalars and arrays; a property may be absent only when the parsed systemd version is
   older than its introduction version; S4b units (no `RestartKillSignal=SIGTERM` line) accept `RestartKillSignal`
   0 or 15. Unit files are not version-gated: older managers ignore unknown keys with a warning and the exact
   on-disk grammar stays one render per generation.
2. Race (context.rs, update.rs): systemd version and account home cached on `Context`; `verify_fragment` reads
   `FragmentPath` and `DropInPaths` in one `systemctl show`; the window between `stop_host()` and
   `systemctl --user stop` is then 3 manager calls (fragment, GetAll, idle state). Test counts them.
3. launchd stop (launchd.rs): `sw_vers -productVersion` major < 15 (or unreadable) -> plain `launchctl bootout` then
   bounded poll until `launchctl print` reports the typed "Could not find service" absence (any other error is
   indeterminate, never absence) and the old pid exited (120 s, same budget as --wait); a timeout stays on the existing
   uncertain-stop recovery path. 15+ keeps `bootout --wait`. Recovery text uses plain `bootout`. That `--wait` is
   missing before macOS 15 is reported by the issue and not verified on a 13/14 machine here; plain bootout + poll is
   correct either way.
4. SSH upgrade: new `goat2-host service activate --data-dir D` (config.rs + main.rs + service.rs). It classifies the
   registration from `service status` and acts only on positive proof:
   - not installed (no owned definition; foreign or loaded-without-file states already error) -> `service install`;
   - installed, registered executable proven (loaded job verified) and managed under the same prefix as the running
     launcher, and the launcher's own reported version equals its version folder -> `service::update` (keeps saved
     PATH and port, stops, swaps, verifies the new version, rolls back; launchd commits the stable copy only after a
     verified start). If the update fails and the registration is back on the old version, the `~/.local/bin`
     launchers that point at the failed version are switched back to the old version folder with the updater's
     ownership-checked atomic `switch_launchers`;
   - anything else (unmanaged executable, unproven loaded job, status error) -> refuse before any change, naming the
     manual command.
   `ACTIVATE_SCRIPT` calls `service activate`; only when an older launcher answers "unknown service command activate"
   and its `service status` reports `"installed":false` does it fall back to `service install`; an installed service
   with an older launcher is refused with a message. The keepalive branch (no user manager) is unchanged.
   `ServiceCommand` is unchanged so Windows files (#4763) are untouched.
5. plist ownership (launchd.rs): structural, keeping the O_NOFOLLOW regular-file snapshot, identity and loaded-job
   checks: exact outer key set; `Label`; `ProgramArguments` = absolute goat2-host + serve --wait --data-dir <dir>
   [--port n]; `EnvironmentVariables` exact key set: `PATH` (string, no control chars), `GOAT2_HOST_OWNER=service`,
   `GOAT2_SERVICE_UNIT=<label>.plist`, and either no allocator keys or all of them with their exact values plus the
   marker; `WorkingDirectory` canonicalising to the account home; `ProcessType`, `RunAtLoad`, `KeepAlive`,
   `ThrottleInterval`, `ExitTimeOut`, `StandardOutPath`/`StandardErrorPath` exact. Negative tests for extra keys
   (DYLD_INSERT_LIBRARIES, Program, WatchPaths), missing keys and wrong values.
   `--no-start` over a loaded job: still refused whenever a staged copy differs or the executable/port would change;
   otherwise the plist is rewritten with the saved PATH and port (schema convergence only).

Plan audit r1 (Terra xhigh, 2026-12-09) P1s folded: property dates from D-Bus sources (1); launcher rollback and no
silent install fallback for an existing service (2, 3); --no-start keeps the staged-copy refusal (4). P2s folded:
typed absence in the bootout poll (5), exact key sets (6), typed GetAll values and S4b-only 0 (7). Not adopted: GOAT 1
`serviceUnitRepoint.ts` refuses a downgrade; this lane keeps the current upgrade semantics (no version ordering).

Out of scope (other lanes): fleet_updater/runtime_install* (#4746-#4751), Windows service (#4763), NSIS (#4764),
manifest signing (#4762).

## Decisions
- Gate verification by version, not unit emission (reason in plan 1). Lane, 2026-12-09.
- New `service activate` verb instead of a field on `ServiceCommand::Install` (keeps windows.rs out of the diff and
  keeps `service install` meaning "register with this shell's PATH"). Lane, 2026-12-09.
- Launcher restore after a rolled-back activation: per-slot atomic exchange (renameat2 RENAME_EXCHANGE / renamex_np
  RENAME_SWAP), the displaced entry verified to be the failed version's link, otherwise exchanged back; a temporary
  entry is deleted only when it is provably the link the restore made, anything else is kept and reported. The
  installer has no selection lock to share, so no common lock (plan audit r2 P1, partially adopted). Lane, 2026-12-09.
- Activation passes the planned old version to `systemd::update_expecting` / `launchd::update_expecting`, checked
  under the unit lock before any change (C-Gate r1 P1 3). `service::update` and Windows are unchanged.
- systemd `--port`: no owned systemd unit can carry one (every render uses port 0 and `validate_definition`
  accepts only that); the reviewer retracted the finding in C-Gate r2. The port is a launchd concern and is kept there.
- Not adopted: GOAT 1 `serviceUnitRepoint.ts` downgrade refusal; an end-to-end SSH test against real managers
  (the shell fake plus unit tests of each piece stand in).

## Reviews
- Plan audit (Terra xhigh): r1 4 P1 + 3 P2, folded at d5f0bd98e3; r2 one P1 left (launcher transaction), handled as
  in Decisions.
- C-Gate (Terra xhigh): r1 at 33998a1f2e6 3 P1 (systemd port, launcher race, stale plan) + 2 P2; r2 at 9f8f9166a2c:
  stale plan resolved, port retracted, launcher second-exchange race left -> fixed at 076d2b0341d with a test.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/da549a8a | #4765 lane | systemd, launchd, SSH activation | base e3ba18d2d3; final head in the PR (2026-12-09) |

## Verification Proofs
Red first, observed now: each fix reverted on its own makes its new test fail, restored it passes:
property gating -> issue4765_every_supported_systemd_version_runs_every_command; S4b 0 ->
issue4765_s4b_unit_with_unset_restart_kill_signal_migrates; account-home cache -> issue4765_update_stops_the_manager_job_within_three_calls_of_the_host_stop;
baseline ACTIVATE_SCRIPT -> macos_upgrade_installs_files_only_then_switches_the_service_to_the_new_version and
an_older_launcher_never_reinstalls_an_installed_service; post-exchange check -> a_launcher_changed_at_the_exchange_is_put_back
and an_entry_changed_again_before_the_exchange_back_is_kept; planned version -> issue4765_update_planned_against_another_version_changes_nothing.
Final-head gates are listed in the PR body (Linux lane machine and a macOS 27 lane Mac).
Real manager facts, observed now on systemd 255: GetAll a{sv} typed shape; unset RestartKillSignal reads 15.
NOT RUN: real systemd 240-254 managers (modelled from the tagged D-Bus sources); real macOS 13/14 (no such machine;
the --wait gap is the issue's report); end-to-end SSH upgrade against real managers.

## Open Gaps
- P2 (fix forward): an end-to-end SSH activation test with a real goat2-host and simulated managers.
- P3: a shared launcher selection lock between install-goat2-server.sh and activation.
