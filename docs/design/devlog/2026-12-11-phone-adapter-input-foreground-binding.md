# Phone Adapter `foregroundBinding` & `adapter/input.rs` Performance / Snapshot-Preservation Fix

## Goal
Eliminate the 32 s `SwipeMotion::Place` hang, the redundant per-tap `+1.0–1.5 s` interactive `observe()` overhead, and the hidden interactive snapshot ring eviction (`stale_snapshot`) in `crates/goat2-phone`, while preserving 100% of fail-closed security invariants (foreground binding, hard-denied app policy, lock screen, secure screen, secure-element trajectory screening, privacy curtain, contact-release tainting, and UDS peer binding).

## Baseline & Audit Evidence
- **Base commit**: `25770db0518` (`origin/goat2`, 2026-12-11).
- **Root causes observed in code (at `25770db0518`)**:
  1. `crates/goat2-phone/src/adapter/input.rs`: `SwipeMotion::Place` and non-default edge swipes decomposed into 19–41 `TouchMove` events, and `send_live_input` ran `verify_sidecar_mutation_foreground` -> full interactive `sidecar.observe()` on every single `TouchMove` when atomic sidecar capabilities were not negotiated.
  2. `crates/goat2-phone/src/adapter/state.rs`: pre-input foreground verification called interactive `observe` (`background` absent/false), adding full screenshot/AX latency before every `tap`/`pressKey`/`TouchBegin` and pushing a hidden snapshot ID that evicted the caller's active `snapshotId` on the sidecar ring.
  3. `crates/goat2-phone/src/adapter/input.rs`: paced swipe future cancellation had no RAII `TouchCancel` guard or release-gated taint, risking a stuck touch contact on timeout/abort.
- **Red-first reproduction (observed on `25770db0518`)**: 5 deterministic unit tests added to `crates/goat2-phone/src/adapter_input_tests.rs` failed 5/5 (30 internal `observe` calls on a 400 ms `Place` swipe; `stale_snapshot` on consecutive taps; no atomic `act(Swipe)`; no RAII `TouchCancel` or taint on drop).
- **`device.open` `quickStart` check (inferred from reading code, out-of-scope verify-only)**:
  - `crates/goat2-host-device/src/device/agent.rs:108-159` (`device_quick_start`): up to date (`screen.phone()`, default-on `hard_denied_app`).
  - `crates/goat2-host-device/src/device/service_ops.rs:485-498` (`agent_target` physical-iOS branch): still references legacy HTTP bridge endpoints (`/api/device/physical-ios/{id}/...`) and opt-in sensitive-app wording, explicitly pinned by `crates/goat2-host-device/src/device/physical_ios_wiring_tests.rs:1984-1994`. Left untouched to keep PR scope focused; tracked as a follow-up gap.

## Decisions
1. **Explicit capability negotiation bound to UDS peer identity (`crates/goat2-phone/src/sidecar.rs`, `crates/goat2-phone/src/sidecar/uds.rs`, `crates/goat2-phone/src/adapter/state.rs`)**:
   - Negotiate `foregroundBinding`, `dispatchSecurityGuard` (alias `atomicDispatchGuard`), `atomicSwipeMotionEdge`, `atomicSwipeSecureScreening`, and `backgroundObserve` via `status` / `ping`.
   - Bind cached capabilities to `SidecarInstanceKey` (`daemon_generation`, `socket_path`, Unix `(dev, ino)`, `peer_pid`), verified pre/probe/post (`matches_probe_and_post`), and enforce `UdsPeerIdentity` on the connected socket in `uds_roundtrip` strictly **before** writing request bytes.
   - Fast-path skipping of per-action/per-move probes requires verified peer + `foregroundBinding` + `dispatchSecurityGuard` (+ `atomicSwipeSecureScreening` when trajectory screening applies), while still evaluating host `policy_guard` per event.
2. **Atomic swipe wire fields & secure-element trajectory screening (`crates/goat2-phone/src/protocol.rs`, `crates/goat2-phone/src/swipe.rs`, `crates/goat2-phone/src/adapter/input.rs`, `crates/goat2-phone/src/adapter/actions.rs`)**:
   - Add `#[serde(default, skip_serializing_if = "is_default_*")]` `motion` and `edge` fields to `PhoneCommand::Swipe` and `DriverCommand::Swipe` (`crates/goat2-phone/src/engine/execution.rs`, `crates/goat2-host-device/src/physical_ios/native_backend.rs`).
   - Route `SwipeMotion::Place` / edge swipes atomically via `act(Swipe)` when `atomicSwipeMotionEdge` is advertised; refuse honestly (`unimplemented`) on legacy daemons where `live_input` is unimplemented instead of silently discarding `motion`/`edge`.
   - Screen full swipe and `TouchMove` segments via Liang-Barsky `segment_intersects_box` against freshly verified secure boxes whenever the peer lacks `atomicSwipeSecureScreening`, and route swipe batches stepwise on non-atomic or swapped peers.
3. **Background probes & legacy snapshot desync protection (`crates/goat2-phone/src/sidecar.rs`, `crates/goat2-phone/src/adapter/state.rs`, `crates/goat2-phone/src/adapter/actions.rs`)**:
   - Send `background: true` on pre-input verification probes (`observe_background_with_identity`). Preserve cached interactive `snapshot_id` / `cover_elements` only when `backgroundObserve` is advertised or the returned `snapshot_id` matches the cached one; otherwise invalidate fail-closed and refuse in-flight ref commands (`stale_snapshot`) so host and legacy daemon states never diverge.
4. **RAII `TouchCancelGuard`, per-device serialization & capture-start taint ordering (`crates/goat2-phone/src/adapter/input.rs`, `crates/goat2-phone/src/adapter/state.rs`)**:
   - Guard active paced gestures with peer-bound RAII `TouchCancelGuard` + synchronous `confirm_touch_cancel_and_taint` on unknown/failed `TouchBegin` or mid-gesture failures.
   - Retain all unconfirmed `PendingContactRelease` obligations per device (never overwritten by later taints), serialize mutating admission and `clear_taint` retries behind per-device `device_recovery_locks`, pin every `TouchMove`/`TouchEnd`/`TouchCancel` to the original `TouchBegin` peer, and stamp observations with capture-start generation (`obs_seq`) so observations started before contact release cannot clear taint.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-phone-adapter-input-observe` | Phone adapter input/foregroundBinding lead | `crates/goat2-phone`, `crates/goat2-host-device` (`native_backend.rs`), devlog | Pre-devlog tip `db8530da681` (2026-12-11; updated in final commit on PR) |

## Review History (Independent Codex `gpt-6.1-terra` high)
- R1 (`6c0b671e79e`): 0 P0 / 6 P1 / 3 P2 -> fixed in `027bef63086`.
- R2 (`027bef63086`): 0 P0 / 6 P1 / 2 P2 -> fixed in `e918dff7992`.
- R3 (`e918dff7992`): 0 P0 / 4 P1 -> fixed in `0b291dbd506`.
- R4 (`0b291dbd506`): 0 P0 / 4 P1 -> fixed in `a1fd1104377`.
- R5 (`a1fd1104377`): 0 P0 / 2 P1 -> fixed in `db8530da681`.
- R6 (`db8530da681`): **0 P0 / 0 P1 / 3 P2 / 0 P3** -> all 3 test-only P2s addressed in final test-polish commit.

## Verification Proofs
All Rust commands run with `CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4` after final commit:
- `cargo fmt --check` -> exit 0
- `cargo clippy -p goat2-phone -p goat2-host-device --all-targets -- -D warnings` -> exit 0 (0 warnings)
- `cargo test -p goat2-phone` -> 101 passed, 0 failed
- `cargo test -p goat2-host-device physical_ios::native_backend_tests` -> 10 passed, 0 failed
- `cargo test -p goat2-host-screen phone_` -> 71 passed, 0 failed
- `node scripts/check-discipline.ts 25770db0518 HEAD` -> `discipline: 0 finding(s)`
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`

`NOT RUN:`
- Whole-workspace `cargo test --workspace` (intentionally avoided on local MacBook Pro per lane resource rules; fast/full CI covers cross-platform workspace checks).
- Real physical iOS device / live updated sidecar E2E (pending companion sidecar release advertising the new capability flags).

## Open Gaps
1. **Follow-up (P2, out of scope)**: Update legacy physical-iOS HTTP-bridge wording in `crates/goat2-host-device/src/device/service_ops.rs:485-498` and its assertion in `crates/goat2-host-device/src/device/physical_ios_wiring_tests.rs:1984-1994`.
2. **Follow-up (companion sidecar)**: Ensure the physical-iOS sidecar advertises `foregroundBinding`, `dispatchSecurityGuard`, `atomicSwipeMotionEdge`, `atomicSwipeSecureScreening`, and `backgroundObserve` once those server-side guarantees ship, and run live device E2E against that build.
