# 2026-12-07 Device Sidebar render & orientation handoff + `screen.phone()` bind/provisioning

Lane `goat2_neon_device_sidebar_black_canvas_and_phone_bind`. Base: `origin/goat2` (`cb48c6861d5`, includes PR #4295 macOS UDS `sun_path` fix).

## Cause

### 1. Expanded Device Sidebar black canvas & 3D bricking (`apps/web/src/v1/...`)
- `DeviceStreamView.tsx`, `DevicePhoneViewport.tsx`, and `DeviceDuoViewport.tsx` relied on ref callbacks (`mountViewer`, `mountCanvas`, `attachMjpegImage`, `hostRef`) and callbacks (`onResetReady`, `onInputCancel`) without explicit memoization, and `DeviceStreamView.tsx` mutated `activeDeviceKeyRef.current` during render.
- When `DeviceStreamView` re-rendered after mounting 3D (e.g., on `IOS_TAG_SCREEN_CONFIG`, `onInputConnected`, or resize), React 19 re-ran `mountViewer`'s cleanup (`viewer.dispose()` -> `WEBGL_lose_context`) and immediately re-invoked `mountViewer` on the same bricked `<canvas>`, permanently marking 3D unavailable (`"3D is unavailable on this browser"`) and forcing Flat mode.
- On the same re-renders, unmemoized `mountCanvas` detached and re-appended the `desynchronized: true` WebGL2 `session.canvas` (`canvas.remove()` / `node.append(canvas)`), clearing its compositor swapchain to solid black on idle simulator frames, while `attachMjpegImage` restarted `image.src`.
- In `apps/web/src/v1/packages/client-runtime/src/device/stream.ts`, `paint()` updated `screen` only on `android`; on `ios`, frames arriving before `0x82` left `screen` null, and native orientation flips (portrait <-> landscape) did not update `screen` until `0x82` caught up.

### 2. `screen.phone()` failing with `phone_refused` / `device_not_found`
- `crates/goat2-host/src/server.rs` instantiated `Goat2PhoneEngine::new_default()` (`data_dir: None`, `auto_install: false`), causing `provision_sidecar` to fail immediately with `NotProvisioned` whenever `agent-iphone` was not bundled beside `goat2-host`.
- `crates/goat2-phone/src/provision.rs` rejected published prerelease binaries whose `--version` prints the base Cargo crate semver (`agent-iphone 0.1.0` for `0.1.0-alpha.1`).
- `crates/goat2-phone/src/adapter.rs` gated `list_devices()`, `describe_summary()`, and `emergency_stop_all()` on `is_attached_socket()`, skipping lazily spawned sidecars (`attach_existing_socket: false`), and `default_device_id()` returned the first entry (which can be a shutdown simulator with `locked: null`) ahead of booted simulators (`locked: false`).
- `crates/goat2-host-screen/src/screen/phone_engine.rs` discarded `discover_devices()` results and errors in `handle_bind` and mapped `AdapterError::Unimplemented(_)` to generic `phone_refused` instead of honest `phone_unavailable`.
- `crates/goat2-host-core/src/core/mcp_ops.rs` omitted `{"kind": "phone", ...}` from `screen.run` `availability`.

## Change

- **Web device views (`apps/web/src/v1/components/device/` & `apps/web/src/v1/packages/client-runtime/src/device/stream.ts`)**:
  - Moved `activeDeviceKeyRef.current` sync into `useEffect` and memoized `onResetReady`, `onInputCancel`, `mountCanvas`, `attachMjpegImage`, and `hostRef` with `useCallback`.
  - Keyed `DevicePhoneViewport` and `DeviceDuoViewport` inner canvas components by `source` canvas (`WeakMap`), kept callback/client refs synced in `useLayoutEffect`, and stabilized `mountViewer` via `useCallback(..., [source])`.
  - Seeded iOS `screen` in `stream.ts` `paint()` when `screen === null` and synced non-Duo portrait/landscape frame aspect flips without clobbering portrait-native rotated `0x82` configs.
  - Updated `scripts/v1-lift.d/device.txt` adapted SHA-256 hashes.
- **Rust phone sidecar & `screen.phone()` (`crates/goat2-phone/`, `crates/goat2-host-screen/`, `crates/goat2-host/`, `crates/goat2-host-core/`)**:
  - Accepted exact base semver in `provision::version_matches` for prerelease pins while still failing closed on mismatched versions; added `auto_install_override_from_env`.
  - Added `SidecarConfig::for_data_dir`, `SidecarTransport::has_running_child`, `Goat2PhoneAdapter::for_host`, `Goat2PhoneAdapter::{has_local_device, has_active_sidecar, try_list_devices}`, `Goat2PhoneEngine::for_host`, and wired `crates/goat2-host/src/server.rs` to `Goat2PhoneEngine::for_host(&data_dir)`.
  - Guarded `Goat2PhoneEngine::{sync_device_paused, sync_device_control_disabled}` with `has_local_device || has_active_sidecar` so host `DeviceService` state broadcasts never trigger unsolicited HTTPS auto-install or child spawns when no sidecar is active.
  - Extracted pure adapter types and helpers (`select_preferred_device_id`, `sidecar_error_receipt`, `redact_batch_receipts`) into `crates/goat2-phone/src/adapter_helpers.rs` so `crates/goat2-phone/src/adapter.rs` stays under 1000 lines (951 lines).
  - Fixed `Goat2PhoneAdapter::{list_devices, describe_summary, emergency_stop_all}` for lazily spawned sidecars and ranked `select_preferred_device_id` to prefer live/booted devices over shutdown simulators.
  - Fixed `Goat2PhoneEngine::handle_bind` to avoid double-provisioning on `Unimplemented`/`Transport` errors, use `discover_devices()` results/errors directly (with case-insensitive explicit UDID matching), and map unprovisioned/unavailable sidecars to `phone_unavailable`.
  - Added `{"kind": "phone", "available": ...}` to `screen.run` `availability` in `crates/goat2-host-core/src/core/mcp_ops.rs` when `phone_engine` is configured.

## Proof

- **Red-first regressions**:
  - `apps/web/src/v1/seam/goat2/device/DeviceStreamView.browser.test.tsx`: failed before fix with `expected '3D is unavailable on this browser' to be null` and `canvasMutations === 8`; passes after fix (3/3 Chromium tests).
  - `crates/goat2-phone/src/sidecar_tests.rs`: `provisioner_accepts_base_semver_version_for_prerelease_pin_and_rejects_mismatched_semver` failed before fix (`VersionMismatch`); `default_device_id_prefers_booted_simulator_over_shutdown_entries` failed before fix (selected shutdown iPad ahead of booted iPhone).
  - `crates/goat2-host-screen/src/screen/phone_port_tests.rs`: `phone_bind_surfaces_honest_phone_unavailable_when_sidecar_not_provisioned` failed before fix (`phone_refused` / `device_not_found`); added `sync_device_paused_and_control_disabled_never_provision_or_spawn_idle_sidecar` (R1 P1 regression).
- **Verification**:
  - `pnpm --filter @goat2/web exec vitest run --project browser src/v1/seam/goat2/device/DeviceStreamView.browser.test.tsx src/v1/seam/goat2/device/DevicePhoneViewport.browser.test.tsx` (6/6 passed).
  - `pnpm --filter @goat2/web exec vitest run src/v1/components/device/DeviceStreamView.test.tsx src/v1/components/device/deviceStreamSession.test.ts src/v1/components/device/DevicePhoneViewport.test.tsx src/v1/components/device/DeviceDuoViewport.test.tsx src/v1/components/device/DevicePanel.test.tsx src/v1/packages/client-runtime/src/device/stream.test.ts src/v1/packages/client-runtime/src/device/phoneScene.test.ts src/v1/seam/goat2/device/webglFrameRenderer.test.ts` (65/65 passed).
  - `cargo test -p goat2-phone -p goat2-host-screen --lib` (19 + 254 passed).
  - `cargo test -p goat2-host-core --lib -- screen_run_availability browser_helper_host_tests phone_policy` (4/4 passed).
  - `cargo check -p goat2-host --all-targets`, `cargo fmt --check`, `cargo clippy -p goat2-phone -p goat2-host-screen --all-targets -- -D warnings`.
  - `pnpm -r typecheck`, `python3 scripts/v1-lift.py --check` (`0 problems`), `node scripts/check-discipline.ts origin/goat2` (`0 finding(s)`), `0 .dSYM`.
  - `pnpm check:ratchets`: all checks pass except pre-existing `origin/goat2` (`cb48c6861d5`) base-red `rust-file-lines-over-1000: 251 / 250` (this branch adds 0 new files >1000 lines; `adapter.rs` is 951 lines).
- NOT RUN: full workspace `cargo test --workspace`, Linux/Windows cross-OS test runs, load/flake loop on owner's daily Mac.
