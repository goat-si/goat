# 2026-12-08 — Phone & Device Host Fixes (`AND-01`, `SIM-01`/`AND-02`, `SIM-07`, `SIM-11`/`AND-10`, `SIM-13`)

## Scope & Ownership
Base commit: `4ff50f2b100` (`origin/goat2`).
Branch: `goat2_neon_phone_sim_and_host_fixes`.

Fixes 5 confirmed host bugs from the Nightly `.5` iOS Simulator (`870`) and Android Emulator (`875`) dogfood reports strictly within the phone/device host boundary (zero edits in `apps/mobile/`, `crates/goat2-host-cua/`, `crates/goat2-host-screen/src/screen/{apps,dispatch,errors}.rs`, or `crates/goat2-host-skills/`):

1. **`AND-01` — Android AVD name (`goat-dev`) <-> booted ADB serial (`emulator-5554`) alias resolution**
   - `crates/goat2-host-device/src/device/mod.rs`, `types.rs`, `crates/goat2-host-core/src/mcp/device_dispatch.rs`:
     - Maintained `android_avd_aliases` on `DeviceServiceInner`, populated on Android emulator boot/attach and cleaned up on session close (when no open sessions remain), `mark_device_stopped`, `configure(enabled: false)`, `shutdown_all`, and `publish(devices_updated: true)`.
     - Resolved AVD aliases consistently across `open`, `resolve_device` (`screenshot`, `detail`, `run_action` with rewritten canonical `device_id`), `prepare_shutdown_device`, `close_if`, `agent_target`, `pause_device`, `resume_device`, and MCP `device_dispatch` (`device.open` / `device.screenshot`).
     - Added ambiguity guard so multiple booted non-physical Android emulators sharing a `device.name` never silently route to one emulator.

2. **`SIM-01` & `AND-02` DX — `elementRef` (`refId`) normalization, sidecar `snapshotId` forwarding, and unobserved `@eN` `stale_reference`**
   - `crates/goat2-screen-cell/src/prelude.js`, `crates/goat2-host-screen/src/screen/phone_engine.rs`, `crates/goat2-phone/src/adapter.rs`, `sidecar.rs`, `protocol.rs`:
     - Accepted `{ refId, snapshotId }` (`el.elementRef`) alongside `{ ref, snapshotId }` across `phone.tap` / `phone.type` (rejecting conflicting keys and whitespace-only `snapshotId`).
     - Tightened `phone_fill_secret` to accept `handle`/`secretRef`/`secret_ref` only and reject `@eN` element refs and conflicting handle keys.
     - Populated missing top-level `snapshotId` in `handle_observe` replies, forwarded cached `snapshotId` on sidecar `Tap`/`Fill`, and mapped `no_active_snapshot`/`element_not_found`/`stale_reference` UDS errors (and unobserved sidecar `invalid_argument` on valid `@eN`) to `StaleSnapshot` -> `stale_reference` without tainting the session.

3. **`SIM-07` — Rebind lease rehydration**
   - `crates/goat2-host-screen/src/screen/phone_engine.rs`:
     - Rehydrated active `control_epoch` in `handle_bind` when `adapter.lock_state(&device_id)` confirms a live, non-paused, non-expired (`now_ms > 0 && exp > now_ms`), positive-epoch lease owned by `screen-cell:<thread>`, surfacing `controlEpoch` to `prelude.js` while keeping cross-thread isolation strict.

4. **`SIM-11` & `AND-10` — `phone.describe()` orientation sync, `osVersion`, and `android_emulator` capabilities**
   - `crates/goat2-phone/src/engine.rs`, `adapter.rs`, `swipe.rs`:
     - Added `Platform::AndroidEmulator` to `default_sidecar_capabilities()`.
     - Synchronized `session.descriptor.orientation` & `locked` on `CommandEngine` observe and overlaid cached sidecar observation `orientation`, non-generic reported `osVersion`, and `android_emulator` capabilities in `Goat2PhoneAdapter::describe_summary`.

5. **`SIM-13` — Device-scoped `phone.emergencyStop()` vs explicit `{ all: true }`**
   - `crates/goat2-phone/src/engine.rs`, `adapter.rs`, `sidecar.rs`, `crates/goat2-host-screen/src/screen/phone_engine.rs`, `child.rs`, `child/bindings.rs`, `crates/goat2-screen-cell/src/prelude.js`:
     - Scoped `phone.emergencyStop()` to the bound `device_id` by default (`scope: "device"`, per-device `session.emergency_stopped`, per-device lock pause, per-device privacy curtain, per-device HID/stream stop, and sidecar `control { action: "pause", deviceId }` fallback instead of global `estop`).
     - Preserved explicit global `emergency_stop_all()` via `phone.emergencyStop({ all: true })` (`scope: "all"`), targetless `phone_emergency_stop`, and host shutdown.
     - Demoted global stop/curtain onto still-paused devices during partial `resume(device_id)` on both local `CommandEngine` and `SidecarTransport` so a resumed device is immediately usable while unresumed devices stay stopped and curtained.
     - Cleared `BindingTable` and JS `phone.controlEpoch` across matching-device handles (device-scoped) or all handles (`{ all: true }`).

## Local Independent Review
- **Round 1 (`REQUEST_CHANGES`)**: Caught 5 P1 issues (sidecar `resume` not clearing `global_curtain` after `emergency_stop_all`; `CommandEngine` partial `resume` split-brain after `emergency_stop_all`; `run_action` & `agent_target` skipping AVD alias resolution; duplicate booted emulator name clobbering/ambiguity bypass; `emergencyStop({ all: true })` leaving stale `controlEpoch` on sibling phone handles in the same cell), plus P2/P3 refinements (`fillSecret` rejecting `refId`/`@eN`, `pause_device`/`resume_device` alias resolution, `emergency_stop_device` routing precedence, `now_ms > 0` guard, symmetric `"scope": "all"`, whitespace `snapshotId` trim check).
- **Round 2 (`APPROVE`)**: Independent Neon reviewer re-audited all 20 modified files and verified all R1 P1/P2/P3 fixes, lock ordering, disjoint ownership, and GOAT 1 parity.

## Verification
- Red-First tests failed before fixes across all 5 affected crates (`goat2-host-device`, `goat2-host-core`, `goat2-screen-cell`, `goat2-phone`, `goat2-host-screen`).
- Post-R1 fresh verification (all passed, 0 failures):
  - `RUST_TEST_THREADS=4 cargo test -p goat2-phone -p goat2-host-screen -p goat2-screen-cell -p goat2-host-device` (all unit & integration suites passed: `goat2-host-device` 217 passed, `goat2-host-screen` 264 passed, `goat2-phone` passed, `goat2-screen-cell` passed)
  - `RUST_TEST_THREADS=4 cargo test -p goat2-host-core device_dispatch` (9 passed, 0 failed)
  - `cargo clippy -p goat2-phone -p goat2-host-screen -p goat2-screen-cell -p goat2-host-device -p goat2-host-core --all-targets -- -D warnings` (0 warnings)
  - `cargo fmt --all --check` (clean)
  - `pnpm check:ratchets` (pass, `rust-file-lines-over-1000` 244 / 250 — unchanged from baseline)
  - `python3 scripts/v1-lift.py --check` (`0 problems`)
  - `node scripts/check-discipline.ts` (`0 finding(s)`)
  - `0 .dSYM` bundles in `target/debug/deps/`
  - `NOT RUN:` live USB iPhone, iOS Simulator, and Android Emulator smoke (explicitly out of scope for this pure unit/contract lane).
