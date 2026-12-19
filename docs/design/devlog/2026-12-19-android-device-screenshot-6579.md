# Android `device.screenshot` HTTP 503 `hub_rejected` fallback (#6579)

## Goal
`device.screenshot` succeeds on a booted Android emulator even when the upstream device hub (`expo-device-hub` / `serve-emu`) rejects `/api/screenshot` with HTTP 503 (for example when `ffmpeg` is missing), and reports both the hub error detail and actionable next steps if both the hub and `adb exec-out screencap -p` fail.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `ab2291cd87bcc0dab4df13f7286527e4ef586288` (2026-12-19).
- Observed now: `expo-device-hub` (`serve-emu`) runs its streaming pipeline check (`ffmpeg`) before handling `/vendor/serve-emu/api/screenshot`, returning HTTP 503 with a JSON `error` payload when `ffmpeg` is absent.
- Inferred from code: [operations.rs](../../../crates/goat2-host-device/src/device/operations.rs) (`screenshot_with_fallback`) previously discarded the non-2xx hub error body and only fell back to `xcrun simctl io` on iOS, never to `adb exec-out screencap -p` on Android; [actions_android.rs](../../../crates/goat2-host-device/src/device/actions_android.rs) (`screencap_png_result`) did not validate the serial itself before spawning `adb`.

## Decisions
- Fall back to `adb exec-out screencap -p` (`actions_android::screencap_png_result`) on Android when the hub returns a non-2xx screenshot response (`hub_rejected`), preserving Android `FLAG_SECURE` blanking because `adb screencap` runs as the adb shell user.
- Read non-2xx hub error bodies incrementally via `resp.chunk()` up to a 4 KiB cap under a 2s deadline (`read_bounded_error_body`), extract sanitized error detail, and preserve both hub and fallback reasons if fallback fails or returns empty/non-PNG bytes.
- Validate serial identifiers via `validate_udid(serial)?` inside `actions_android::screencap_png_result` before spawning `adb`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/6579-android-device-screenshot` | Android Phone Use lane | `crates/goat2-host-device/src/device/{actions_android.rs,hub_proxy.rs,operations.rs}` | `0fd765315ce49aee5945a63256ddecc981a2d6ff` (2026-12-19, pre-devlog commit) |

## Verification Proofs
- Red-first unit test: `android_hub_503_screenshot_falls_back_to_adb_and_preserves_hub_reason_on_failure` failed before the fix with `DeviceError { reason: "hub_rejected", message: "Device hub rejected screenshot with HTTP 503 Service Unavailable." }`.
- Observed now (combined verification on `48f6f323c6` containing `0fd765315c`):
  - `cargo test -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --lib -- device::operations device::actions_android ...` -> `goat2-host-device`: 12 passed, 0 failed.
  - `cargo clippy --no-deps -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --all-targets -- -D warnings` -> 0 warnings, exit 0.
  - Live Android emulator run through `device.open` + `device.screenshot` against scratch `goat2-host` -> `status: "ok"`, `image/png` (`1080x2400`).
  - `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- Independent review: Round 1 (`CHANGES_REQUESTED`, 2 P1s) and Round 2 (all production code approved; 1 unit-test code assertion fixed in `0fd765315c` and re-verified passing).
- `NOT RUN:` full `cargo test --workspace`, CI workflows (deferred during merge freeze; coordinator adds `ci:*` labels).

## Open Gaps
- None. Ready for coordinator CI labeling and merge after freeze lifts.
