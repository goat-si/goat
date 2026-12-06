# Physical iOS 27.3 Hotfix (`PIOS-273` False `device_locked`, AX/OCR Timeout, Agent Config `baseUrl`)

Opened 2026-12-07.

## Goal

Restore reliable hands-free physical iOS 27.3 automation without weakening lockscreen, incoming-call,
or opt-in sensitive-app guards:

- `/act` (`tap`, `swipe`, `typeText`, `launchApp`) succeeds on an unlocked iOS 27.3 iPhone where
  CoreDevice `get_lockstate()` is unimplemented (`CoreDevice.ActionError code 2`) and Lockdown omits
  `LockState`/`DeviceIsLocked`, while real locked screens still fail closed with `409 device_locked`.
- `/observe` (including `axIncludeFrames: true`) completes within a bounded wall-clock budget
  (`<= 8s` AX budget) without opening a new `ScreenCaptureService` per element or hanging on stalled
  `AccessibilityAudit.iter_elements()` streams.
- Issued `physical-ios-<session>.json` agent config files (and `device.open` `physicalIos` metadata)
  include `baseUrl` (`http://127.0.0.1:<port>`) whenever the local host origin is known, while keeping
  `basePath` and redacting `bearerToken` from `quick_start` and logs.

## Baseline & Audit Evidence

- **Baseline commit:** `origin/goat2` at `13216bdf7a` (2026-12-07).
- **Reported live evidence (2026-12-07, physical iOS 27.3 USB iPhone, unlocked Home Screen):**
  1. `DeviceInfoService(rsd).get_lockstate()` raised `CoreDeviceError (CoreDevice.ActionError code 2): "Action 'com.apple.coredevice.feature.getlockstate' is not implemented."`; Lockdown `LockState` and `DeviceIsLocked` raised `MissingValueError: No such value.`. `classify_foreground_snapshot` called fail-closed `_parse_lockstate(None) -> True`, rejecting every `/act` with `409 device_locked`.
  2. `AccessibilityAudit` returned 18 Home Screen elements with `native_bbox=None`; `ax_elements(ax_include_frames=True)` called `self.screenshot_png(udid)` per element (opening up to 41 fresh `ScreenCaptureService` sessions with no wall-clock or per-item timeout), causing 10-20s `/observe` timeouts.
  3. `physical-ios-<session>.json` wrote `basePath`, `bearerToken`, `hostId`, `projectId`, `udid`, etc., omitting `baseUrl`.
- **Inferred from code at `13216bdf7a`:**
  - [bridge_script.py](../../../crates/goat2-host-device/src/physical_ios/bridge_script.py): `classify_foreground_snapshot`, `foreground_state`, `screenshot_png`, `ax_elements`, `ax_press`, `DeviceBridgeManager.observe`.
  - [device/mod.rs](../../../crates/goat2-host-device/src/device/mod.rs): `DeviceService::write_physical_ios_agent_config` and `DeviceService::agent_target`.
  - [core/mod.rs](../../../crates/goat2-host-core/src/core/mod.rs): `Host::set_mcp_url` did not propagate the local host origin to `DeviceService`.
  - [device_dispatch.rs](../../../crates/goat2-host-core/src/mcp/device_dispatch.rs): `handle_open` constructed `physicalIos` without `baseUrl`.

## Decisions

- **Tri-state lock classification with strict AX fallback (`PIOS-273`):** Use `parse_lockstate_optional`
  inside `classify_foreground_snapshot`. Any explicit `True` lock state, lockscreen bundle
  (`com.apple.springboard.lockscreen`, `com.apple.springboard.cover-sheet`), or unambiguous lockscreen
  AX label/identifier marker (including `platform_identifier`) still sets `locked = True` (`409 device_locked`).
  AX fallback resolves `locked = False` (with `lockStateSource: "ax_fallback"`, `lockStateUnavailable: True`)
  **only** when CoreDevice explicitly reports `get_lockstate()` unimplemented, Lockdown lacks both
  `LockState` and `DeviceIsLocked` (queried individually so `MissingValueError` on `LockState` still
  checks `DeviceIsLocked`), AND `AccessibilityAudit` succeeded with at least one non-lockscreen element.
  Empty AX (`[]`), unexpected lockstate errors, and ambiguous dicts remain fail-closed (`locked = True`).
  Careful lockscreen phrase/exact-label matching avoids false locks on Settings rows such as `"Face ID & Passcode"`.
- **Persistent `ScreenCaptureService` + bounded AX/visual budgets:** Cache `_ServiceSession(ScreenCaptureService(rsd))`
  per UDID on `CoreDeviceTransportAdapter` (evicting cleanly on `close_tunnel`, errors, and `asyncio.CancelledError`),
  reuse `observe()`'s baseline `png` as `before_png`, cap visual highlight diffing (`AX_VISUAL_BUDGET_ITEMS = 12`,
  `AX_VISUAL_BUDGET_SECS = 4.5`, `AX_VISUAL_SHOT_TIMEOUT_SECS = 1.5`), and wrap `AccessibilityAudit.iter_elements()`
  in `_iter_audit_elements_bounded` (`AX_ITEM_TIMEOUT_SECS = 1.5`, `AX_TOTAL_BUDGET_SECS = 7.5`,
  `FOREGROUND_AX_TIMEOUT_SECS = 3.5`).
- **Safe local host `baseUrl` resolution:** Add `DeviceService::set_local_host_base_url` / `local_host_base_url`
  (explicit value set by `Host::set_mcp_url`, falling back to regular non-symlink `<data_dir>/host.json`'s
  `port`, never reading process env vars). Emit `"baseUrl"` in `physical-ios-<session>.json`, surface it in
  `quick_start` (without ever leaking `bearerToken`), and include it in `device.open` `physicalIos` metadata
  when known.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_neon_pios273_ios27_hotfix` | Hotfix Lane 4 | `PIOS-273` lockstate fallback, AX/OCR timeout fix, `baseUrl` in physical-ios agent config | HEAD commit on this branch (based on `13216bdf7a`) |

## Verification Proofs

Observed before fix (red-first):
- `python3 -m unittest -v crates/goat2-host-device/src/physical_ios/test_bridge_script_stream.py` -> FAILED (2 failures: `19 != 1` `ScreenCaptureService` inits; `locked: True` on iOS 27.3 unimplemented `get_lockstate` + missing Lockdown keys).
- `cargo test -p goat2-host-device physical_ios_agent_config_includes_base_url_when_known_and_redacts_token --no-run` -> FAILED to compile (`set_local_host_base_url` missing).

Observed after fix:
- `python3 -m unittest -v crates/goat2-host-device/src/physical_ios/test_bridge_script_stream.py` -> 22 passed, 0 failed (`1.062s`).
- `scripts/disk-preflight.sh` -> ok (kache 2.4.0 healthy).
- `cargo fmt --check` -> 0 diffs.
- `cargo test -p goat2-host-device` -> 155 passed, 0 failed, 2 ignored (`1.35s`).
- `cargo test -p goat2-host-core device_dispatch` -> 8 passed, 0 failed.

NOT RUN: live physical iOS 27.3 USB/Wi-Fi device test on this Linux host; full workspace `cargo test --workspace`; web/desktop/mobile builds.

## Open Gaps

- Verify on a real USB-attached iOS 27.3 iPhone (`observe` with `axIncludeFrames: true`, `/act` tap/typeText while unlocked, and `/act` blocked with `409 device_locked` while locked) after landing.
