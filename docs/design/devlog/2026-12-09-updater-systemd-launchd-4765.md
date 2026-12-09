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

Property introduction versions used for gating (systemd man pages "Added in version"): ExecCondition/Ex, ExecStart..Ex,
OOMPolicy 243; RestartKillSignal 244; RootHash, RootHashPath, RootHashSignature, RootHashSignaturePath, RootVerity 246;
RootImageOptions, MountImages, ExecPaths, NoExecPaths 247; ManagedOOMPreference, ExtensionImages 248; ExecSearchPath
250; ExtensionDirectories 251. Everything else in the checked set predates 240.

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
   bounded poll until `launchctl print` reports the job absent and the old pid exited (120 s, same budget as --wait);
   15+ keeps `bootout --wait`. Recovery text uses plain `bootout`.
4. SSH upgrade: new `goat2-host service activate --data-dir` (config.rs + main.rs + service.rs): with an installed,
   owned registration whose executable is in the managed prefix of the running launcher, it runs `service::update`
   (keeps PATH/port, stops, swaps, verifies version, rolls back; launchd commits the stable copy only after verified
   start); otherwise `service install`. `ACTIVATE_SCRIPT` calls `service activate`, falling back to
   `service install` only when an older launcher answers "unknown service command activate". `ServiceCommand` is
   unchanged so Windows files (#4763) are untouched.
5. plist ownership (launchd.rs): structural: `Label`, `ProgramArguments` (goat2-host serve --wait --data-dir dir
   [--port n]), env `GOAT2_HOST_OWNER=service`, `GOAT2_SERVICE_UNIT=<label>.plist`, `PATH` (string, no control
   chars), optional allocator keys only with their exact values and a marker naming exactly them, `WorkingDirectory`
   resolving to the account home, every other key from the known set with its exact value, no unknown keys.
   `--no-start` over a loaded job with the same executable and port rewrites the plist with the saved `PATH`
   (schema convergence, never a PATH or program change) instead of refusing.

Out of scope (other lanes): fleet_updater/runtime_install* (#4746-#4751), Windows service (#4763), NSIS (#4764),
manifest signing (#4762).

## Decisions
- Gate verification by version, not unit emission (reason in plan 1). Lane, 2026-12-09.
- New `service activate` verb instead of a field on `ServiceCommand::Install` (keeps windows.rs out of the diff and
  keeps `service install` meaning "register with this shell's PATH"). Lane, 2026-12-09.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/da549a8a | #4765 lane | this plan | base e3ba18d2d3 (2026-12-09) |

## Verification Proofs
NOT RUN: all (plan stage).

## Open Gaps
- Plan audit (Terra xhigh) pending.
