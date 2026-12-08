# 2026-12-08 Physical Android: operator Enable control

Branch `goat2_wave_n_physical_android_enable_control`, based on `34876120957e` (`origin/goat2`).

## Goal

An operator can grant and revoke agent control of a physical Android phone from the Device panel, the open device bar
and Settings > Devices. Before this change `screen.phone()` `claimControl` and every mutation on a physical Android
phone always answered `control_disabled`, and nothing in the product could change that.

## Baseline & audit evidence (read on `34876120957e`)

- `crates/goat2-host-core/src/core/phone_policy.rs` (`check_mutation`): any physical device whose
  `allow_control != Some(true)` is denied `control_disabled` (fail-closed, correct).
- Both Android discovery paths build rows with `allow_control: None` (`crates/goat2-host-device/src/device/operations.rs`
  hub list, `crates/goat2-host-device/src/device/android_adb.rs` `list_adb_devices`); only physical iOS had a
  control-mode route and policy store.
- Web: `DeviceSettingsScreen.tsx` showed `state.agentAccessEnabled` as the Android row's control state, and the
  `Enable control` buttons in `DeviceWorkspace.tsx`, `DevicePanel.tsx` and Settings rendered for iOS only.

## Decisions

- **Authority**: `DeviceServiceInner::android_control_grants` keyed by `(host_id, adb serial)`, in memory only. Every
  `publish` overlays `allow_control = Some(grant present)` on physical Android rows, so discovery, `/api/device/state`
  and SSE always carry an explicit `false` or `true`; emulators stay `None`. `HostPhoneAccessPolicy` reads the same
  published state, so no second store exists.
- **Lifecycle**: host restart, device support off and shutdown clear every grant; a phone that leaves discovery loses
  its grant (a reconnect starts read-only); `POST /api/device/adb/disconnect` revokes before dropping the transport.
  Emergency stop pauses the phone as before (policy answers `device_paused`) and keeps the grant until the operator
  resumes, matching physical iOS.
- **Aliases (fail closed)**: each adb transport row needs its own grant. A grant records the hardware serial adb reports
  for that transport (`ro.serialno`, read in the route before the grant; tests substitute a fixed table). A revoke, from
  the route or from `POST /api/device/adb/disconnect` (row listed or not), drops under one lock the target and every
  other grant on the host not proven to be a different phone: both grants must carry hardware serials and differ.
  Serials that derive from each other (USB serial and its mDNS name) always count as the same phone. adb never runs on
  a revoke path, so no alias stays usable while a revoke waits on adb. Round 1 review (P1 x2) found the earlier
  version left an `ip:port` grant live when adb discovery failed and skipped hardware aliases on disconnect.
- **No stale grant after a revoke**: every revoke (operator, adb disconnect, device support off, shutdown) bumps a
  host-wide generation. The route reads it before the adb identity lookup and the grant is refused with 409
  `control_changed` if a revoke landed meanwhile (round 2 review P1). Red first: without the check both race
  tests fail. Discovery also bumps it when a physical Android row disappears, so a grant waiting on adb cannot land on
  a phone that dropped out and reconnected (round 3 P1, `a_reconnect_during_a_pending_grant_starts_read_only`).
- **Route**: `POST /api/device/android/control-mode {serial, allowControl, hostId?}` with the same UI-bearer and origin
  checks as `/api/device/android/resume` (agent tokens refused), `deny_unknown_fields`, 4096 B body cap. Unknown
  serial 404, emulator or bad serial 400, other host 503, device support off 403 `device_support_disabled`.
- **Revocation reaches the engine at once**: `PhoneEngineBridge::revoke_device_control` (default no-op) is called
  for each revoked serial before the route answers; the host-core bridge forwards it to
  `PhoneEngine::revoke_device_control`. The device event watcher also revokes on the `Some(false)` transition.
- **Web**: `deviceAndroidControlMode` / `deviceEnvironment.androidControlMode` (iOS calls unchanged); Enable / Disable
  control in the open-device bar, a Control toggle on Device panel rows, and the Settings row toggle using the host's
  `allowControl`. A remote machine's Settings page shows the Android status without a toggle: the Pen 2
  `device_settings` contract has no Android control request yet (follow-up).

## Proof

Observed on the branch before commit:

- `cargo test -p goat2-host-device -p goat2-host-core`: 243 and 1451 passed, 0 failed.
- New tests: `device::android_control_tests` (5), `android_routes::tests::android_control_mode_route_is_operator_only_and_validates_the_device` and `a_revoke_during_a_pending_grant_wins`,
  `phone_policy::tests::host_phone_access_policy_gates_physical_android_on_operator_grant`. Red first: with the publish
  overlay disabled the host-core policy test fails.
- Web: vitest on the device, preview-session and settings suites (103 files, 808 tests) green; red first, 12 new
  assertions failed on the old UI.

NOT RUN: a live physical Android phone end to end; a route-level `adb/disconnect` test (it would run real adb; the
service revoke it calls is covered, review P2 fix-forward); the Pen 2 remote Settings toggle (not built in this change).

