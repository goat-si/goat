# Track 6C-2: emulator CPU runaway and device action parity

## Goal
Stop Android emulators GOAT starts from pinning host cores (an idle AVD measured 803% CPU), add an idle auto-shutdown for
emulators GOAT booted, and close `DeviceActionInput` gaps for `openUrl`, `setAppearance`, `launchApp` and `terminateApp`
on the Android emulator and iOS Simulator.

## Baseline & Audit Evidence
Base `origin/goat2` `96ca4710a1`.

- Launch flags (`crates/goat2-host-device/src/device/android_env.rs` `build_emulator_extra_args`, fed into
  `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS` by `local_host.rs`) already capped `-cores` at 4 (and at host cores), forced
  `-no-snapshot-save`, and set `-gpu host` on macOS/Windows or the software renderer on headless Linux (a Linux desktop
  keeps the emulator's own `auto`). `-no-audio` was missing.
- Idle reclaim (`mod.rs` `reclaim_idle_if_due`) stopped only the hub and physical iOS streams; nothing stopped an
  unused emulator. `android_adb::kill_emulator` existed and refuses non-`emulator-<port>` serials.
- `openUrl`, `setAppearance`, `launchApp` and `terminateApp` were wired on both platforms (`actions.rs` simctl,
  `actions_android.rs` `am`/`monkey`/`cmd uimode`), matching GOAT 1 `apps/server/src/device/DeviceActions.ts` at
  `916b5ccc1b2` (lines 283-290, 357, 443-456). Gap shared with GOAT 1: `am start` and `monkey` print
  `Error: Activity not started ...` / `** No activities found to run, monkey aborted.` and can exit 0 (old adb drops
  every exit code), so a failed action reported success.
- Device actions are not in `goat2-host-mcp-catalog` or the phone-use skill (HTTP route and UI only): no catalog change.

## Decisions
- `-no-audio` is added unless the operator passed `-audio` or `-no-audio` (QEMU's audio backend polls a host thread).
- New `device/emulator_idle.rs`: the idle sweeper stops an emulator with `adb emu kill` once it has been unused for
  `DeviceIdleConfig::emulator_idle_timeout` (default 15 min; `GOAT2_EMULATOR_IDLE_TIMEOUT_SECS`, `0`/`off` disables).
  Candidates are only `booted_by` records on this machine with an `emulator-<port>` serial that are not listed as
  physical, non-Android, shut down or paused. Busy (clock reset) while an agent session or pending release holds it,
  any device is booting, or any hub lease is open: every preview path (`hub_proxy.rs`, `mjpeg.rs`) holds a hub
  lease beside its serve-emu viewer guard. The stop rechecks and claims `shutdown_gate` under `lifecycle_lock`
  (the same admission rule as `close({shutdown:true})`), restores keep-awake, kills, then marks the device stopped and
  drops its boot record. A failed kill waits another full timeout. Under `cfg(test)` the default killer refuses.
- Review round 1 (`xai/grok-4.7` xhigh, BLOCK on one P1) fixed forward:
  - P1: the stop now takes the hub's stop claim in the same critical section as the gate (refused while a lease is open),
    so a preview, WebRTC peer, phone relay call or hub RPC that starts during the stop waits until it ends. A last
    candidate check (listed, booted, unpaused, still GOAT's, no session) runs right before the stop with no await between.
  - P2: a record is a candidate only while its serial is listed as a booted, unpaused emulator under the AVD name GOAT
    booted (an unlisted serial or a reused port is never stopped). The stop goes through the hub's
    `/api/devices/shutdown` like `close({shutdown:true})` (`adb emu kill` fallback, or directly when the hub is stopped).
    `GOAT2_EMULATOR_IDLE_TIMEOUT_SECS` is in `HOST_RUNTIME_ENV_KEYS` so child hosts keep their own default.
  - P3: the monkey check matches any `** ... monkey aborted` line. Not changed: any hub lease or boot keeps every
    GOAT-booted emulator busy (coarse, on the safe side).
- Android `shell()` actions now fail on such an exit-0 error line (`android_reported_error`).

## Verification
Red first: 9 new or updated tests failed against stubs (launch-flag expectations, `android_reported_error`, idle clock,
three idle-shutdown service tests), then passed. Round 1 regressions (unlisted/reused serial, leases waiting during a stop)
failed against the first version of `emulator_idle.rs` and pass now.

- `cargo test -p goat2-host-device`: 293 passed, 0 failed, 1 ignored.
- `cargo fmt --all --check`, `python3 scripts/v1-lift.py --check` (0 problems).
- Clippy, workspace check, `pnpm check:ratchets` and `check-discipline`: see the PR body for the run on the pushed head.

NOT RUN: a live emulator on a real host (CPU measured before/after, real `adb emu kill` after the idle timeout).
