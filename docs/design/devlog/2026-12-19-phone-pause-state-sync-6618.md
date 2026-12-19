# Phone Use pause state sync between engine/sidecar, host, and Devices panel (#6618)

## Goal
An engine- or sidecar-level pause (such as `emergencyStop` or a per-device sidecar pause) can never silently diverge from `DeviceService` / Devices panel (`deviceMeta.paused`), `phone.describe()` (`collabState`), or `phone.claimControl()`: any paused device always renders as paused and resumable by a person in the Devices panel, refuses `claimControl()` fail-closed while paused, preserves emergency-stop semantics across `device.close(shutdown: false)` + `device.open`, and recovers cleanly after an operator clicks Resume.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `ab2291cd87bcc0dab4df13f7286527e4ef586288` (2026-12-19).
- Inferred from code and verified by red-first unit tests:
  - [adapter.rs](../../../crates/goat2-phone/src/adapter.rs) / [engine.rs](../../../crates/goat2-phone/src/engine.rs): `Goat2PhoneAdapter::pause()` and `CommandEngine::pause()` did not update `is_device_stopped()`, so `DeviceService` left `dev.paused = None` (hiding the Paused bar and Resume button in `DeviceWorkspace.tsx`) and `phone.describe()` reported `collabState: "CONTINUE"`.
  - Observed sidecar `paused: true` responses and `control_paused`/`device_paused`/`emergency_stopped` refusals were never latched upward into `is_device_stopped()` or pushed to `DeviceService` SSE subscribers via `notify_state_changed()`.
  - [phone_engine_support.rs](../../../crates/goat2-host-screen/src/screen/phone_engine_support.rs): `PhoneDescribe` did not clamp `collabState` when `locks[].paused == true` or `is_device_stopped == true`.
  - [resume.rs](../../../crates/goat2-phone/src/adapter/resume.rs): `agent-iphone` rejects `control { action: "resume_all" }` with `ERR invalid_argument` (swallowed as `Ok(false)`), leaving sidecar devices paused while host pause state cleared.

## Decisions
- Track sidecar pause state monotonically and fail-closed (`latch_sidecar_paused` / `latch_sidecar_pause_receipt` in [adapter.rs](../../../crates/goat2-phone/src/adapter.rs)) so read-only calls (`observe`, `describe`, `lock_state`) can only latch `paused: true` upward and can never silently clear an active pause or trigger an automatic `sidecar.resume()`. Only explicit operator resume paths (`resume`, `clear_device_stopped_state`, `resume_all`) may clear pause state.
- Wire an adapter pause-state change callback into [phone_policy.rs](../../../crates/goat2-host-ports/src/phone_policy.rs) so engine/sidecar pause transitions immediately notify `DeviceService::notify_state_changed()` SSE subscribers (`dev.paused = Some(true)`).
- Clamp `phone.describe()` `collabState` away from `"CONTINUE"` whenever `is_device_stopped` or `locks[].paused` is true, and gate `phone.claimControl()` fail-closed when paused.
- In [estop.rs](../../../crates/goat2-phone/src/engine/estop.rs), [engine.rs](../../../crates/goat2-phone/src/engine.rs), and [resume.rs](../../../crates/goat2-phone/src/adapter/resume.rs): only mark `CommandEngine::paused_devices` when `locks.pause` succeeds; resume local engine directly (`resume_if_present`) and resume the sidecar only when active without spawning an unsolicited sidecar or leaving `paused_devices` wedged.
- On `resume_all`, fall back to per-device sidecar `resume` when bulk `resume_all` is unsupported.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/6618-phone-pause-state-sync` | Android Phone Use lane | `crates/goat2-phone/src/{engine,engine/estop,adapter,adapter/*,tests}.rs`, `crates/goat2-host-screen/src/screen/phone_*.rs`, `crates/goat2-host-ports/src/phone_policy*.rs` | `bb83fdcb5c2edab70e2c4d5d962e87b54f639b54` (2026-12-19, pre-devlog commit) |

## Verification Proofs
- Red-first unit tests failed before the fix across `goat2-phone`, `goat2-host-screen`, and `goat2-host-ports` (`is_device_stopped` returned `false`, `describe()` reported `CONTINUE`, SSE notification timed out).
- Observed now (combined verification on `48f6f323c6` containing `bb83fdcb5c`):
  - `cargo test -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --lib -- ...` -> `goat2-phone`: 105 passed, 0 failed (including `adapter_pause_surfaces_in_is_device_stopped_until_resumed_and_preserves_estop`, `r1_p1_monotonic_pause_latch_and_unregistered_device_best_effort_resume`); `goat2-host-screen`: 104 passed, 0 failed; `goat2-host-ports`: 6 passed, 0 failed (including `engine_originated_stop_notifies_device_service_sse_and_is_resumable_from_devices_panel`).
  - `cargo clippy --no-deps -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --all-targets -- -D warnings` -> 0 warnings, exit 0.
  - Live Android emulator run against scratch `goat2-host`: `phone.emergencyStop()` -> `phone.describe()` returned `collabState: "BLOCKED"` -> `phone.claimControl()` refused `device_paused` (`nothingSent: true`) -> `device.close({ shutdown: false })` + `device.open` preserved `device_paused` -> `GET /api/device/state` showed `paused: true` -> `POST /api/device/resume` returned HTTP 200 -> `GET /api/device/state` cleared `paused` -> `phone.describe()` returned `collabState: "CONTINUE"` and `phone.claimControl()` + `observe()` + `press("home")` succeeded.
  - `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- Independent C4 safety review: Round 1 (`CHANGES_REQUESTED`, 2 P1s + P2/P3) -> Round 2 **APPROVED** on `bb83fdcb5c` with 0 P0/P1 findings.
- `NOT RUN:` full `cargo test --workspace`, CI workflows (deferred during merge freeze; coordinator adds `ci:*` labels).

## Open Gaps
- None. Ready for coordinator CI labeling and merge after freeze lifts.
