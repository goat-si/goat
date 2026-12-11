# Mobile Host/Adapter Hardening: Tier-B Masked PNG, Wait Transient/Stable, Unlocked Home Escape & Android FillSecret

## Goal
Deliver four mobile host/adapter fixes on `goat2` while keeping `crates/goat2-phone/src/adapter/input.rs` strictly untouched (disjoint from sibling input/swipe work):
1. Bounded single-action unlocked `Button("home")` escape under an active `FLAG_SECURE` screen (`crates/goat2-phone/src/adapter/state.rs`, `crates/goat2-phone/src/adapter/actions.rs`).
2. Tier-B masked PNG preservation with strict explicit viewport/scale contract validation and scale-aware direct `is_secure` blackout (`crates/goat2-host-screen/src/screen/phone_observe_image.rs`, `crates/goat2-phone/src/sidecar.rs`).
3. Android `FillSecret` platform propagation and omitted-mode default handling (`crates/goat2-phone/src/adapter.rs`, `crates/goat2-phone/src/swipe.rs`, `crates/goat2-phone/src/adapter/{actions,state}.rs`, `crates/goat2-host-screen/src/screen/phone_engine_handlers.rs`).
4. Transient-redraw-aware `wait_for_text` polling and fail-closed `waitStable` enforcement (`crates/goat2-phone/src/wait.rs`, `crates/goat2-phone/src/engine/execution.rs`, `crates/goat2-phone/src/adapter/actions.rs`, `crates/goat2-host-screen/src/screen/phone_engine_waits.rs`, `crates/goat2-host-device/src/physical_ios/native_backend_uds.rs`).

## Baseline & Audit Evidence
- **Base commit**: `b2d6a662b9d5d5002f5b72f39bb9a9869d237048` (`origin/goat2`, 2026-12-11).
- **Observed baseline defects (inferred from code and verified RED via targeted tests)**:
  - `crates/goat2-phone/src/adapter/state.rs:475`: refused `Button("home")` unconditionally whenever `fresh_secure == true`.
  - `crates/goat2-host-screen/src/screen/phone_observe_image.rs:345-418`: accepted only a subset of viewport/scale shapes, used a fixed `4px` blackout pad regardless of scale (`1.0pt` cover tolerance could exceed `4px` at high scales), did not directly black out `is_secure` element bounds, and did not cross-check contradictory scale aliases.
  - `crates/goat2-phone/src/sidecar.rs:907-936`: `observe_capture_from_receipt` checked only `el.is_secure` and could release direct capture PNGs when `hasPasswordField`/`maskedRegions`/`elementsMalformed` were present on an empty elements list.
  - `crates/goat2-phone/src/adapter/actions.rs:171` & `crates/goat2-phone/src/adapter/state.rs:323,430,483`: hardcoded `Platform::PhysicalIos` for `SecretAccessScope` and `PolicyContext`; `crates/goat2-host-screen/src/screen/phone_engine_handlers.rs:530` defaulted omitted `fillSecret` mode to `FillSecretMode::Keypad` even with a target `refId` or Android device.
  - `crates/goat2-phone/src/wait.rs:90-97`: aborted `wait_for_text` on poll 1 on explicit `transientTransition: true` redraws, while permitting `find_text` without explicit security-clear flags.
  - `crates/goat2-phone/src/engine/execution.rs:73-114` & `crates/goat2-host-device/src/physical_ios/native_backend_uds.rs:667-707`: `WaitStable` could confirm without explicit clear security evidence across the stable window.

## Decisions
- **Unlocked `Button("home")` escape boundary (A-Gate + C-Gate)**: Permitted only for single-action `PhoneCommand::Button { button }` (`home`, case-insensitive) — never inside any `act_batch` (including wait-containing batches) and never for `back`, keys, taps, fills, or swipes. Requires `fresh_locked == Some(false)`, non-empty foreground bundle independent of custom `PolicyGuard`, unconditional `policy_guard.evaluate(...)`, and sidecar `capabilities.foregroundBinding: true` for atomic on-device foreground binding.
- **Tier-B viewport contract (C-Gate Rounds 1–5)**: Separated `ViewportScale::{Explicit, Absent, Invalid}` in `crates/goat2-host-screen/src/screen/phone_observe_image.rs`. Removed heuristic AX-extent scale guessing; require an explicit trusted viewport/scale or pixel coordinate-space contract (`viewportWidth`/`viewportHeight`, snake_case equivalents, `screenWidth`/`screenHeight`, `viewport`/`screenSize`/`geometry` dimension pairs, `scaleFactor`, or explicit `coordinateSpace: "pixels"` / `boundsInPixels: true`), cross-check every supplied alias with zero `or_else` shadowing, enforce `<= 1.0px` max-min image-wide pixel disagreement across all candidates, validate un-clamped region coordinates against image bounds, and black out both `maskedRegions` and `is_secure` bounds with scale-aware padding. Direct capture in `crates/goat2-phone/src/sidecar.rs` stays fail-closed (withholding PNG on any `is_secure`, `hasPasswordField`, `maskedRegions`, or `elementsMalformed` signal).
- **Platform propagation & `FillSecret` default**: Cached per-device `Platform` from `register_device_driver`, device listings, and observations in `Goat2PhoneAdapter`; default omitted `fillSecret` `mode` to `FillSecretMode::Text` when `ref_id.is_some()` or cached platform is Android (`PhysicalAndroid | AndroidEmulator`), keeping `FillSecretMode::Keypad` default when untargeted on iOS/Simulator.
- **Transient wait polling & guarded `waitStable` sampling**: `wait_for_text` polls through `transientTransition: true` only when host curtain is inactive/unchanged, `locked == Some(false)`, `hasPasswordField != Some(true)`, and zero hard security banners/signals or malformed metadata exist (returning `privacy_curtain_active` if unresolved at deadline). `wait_stable_receipt_is_clear` requires explicit `locked == false && secureScreenDetected == false && privacyCurtainActive == false` with zero hard banners/signals/malformed fields. In-process `CommandEngine` (`PhoneCommand::WaitStable`) runs `wait::wait_until_stable` guarded multi-frame observation sampling across `stable_ms`; `daemon_wait_stable` and `handle_wait_stable` enforce the same fail-closed predicate.

## Active Branches/SHAs
| Branch | Scope | Commit SHA (2026-12-11) |
|---|---|---|
| `goat2_mobile-v4-tierb-wait-state` | Initial 4-item implementation + red-first tests | `fef1f505957553547707e4c431d81f58b48a919c` |
| `goat2_mobile-v4-tierb-wait-state` | C-Gate R1 P1 fixes (`ViewportScale`, `wait_stable_receipt_is_clear`) | `a08cd061a52625dda1571bb6db52d872cb03f7ec` |
| `goat2_mobile-v4-tierb-wait-state` | C-Gate R2 P1 fixes (drop heuristic fallback, `wait_until_stable` sampling) | `86fc5cefb9f731b89ebff2ef99a9be674f53c64f` |
| `goat2_mobile-v4-tierb-wait-state` | C-Gate R3 P1 fix (1px image-wide scale disagreement bound) | `dd4b660744249370b483c1e2a9c7979926de444e` |
| `goat2_mobile-v4-tierb-wait-state` | C-Gate R4 P1 fix (cross-check all viewport/scale & pixel-space aliases) | `556892f18012f702a812975dfa4ad0ba0a2ed0cf` |

## Verification Proofs
- **Red-first failures observed on base `b2d6a662b9d5d5002f5b72f39bb9a9869d237048`**:
  - `goat2-phone`: 5/5 new regression tests failed before fixes (`unlocked_home_button_escapes_secure_screen_with_foreground_binding_and_keeps_other_paths_closed`, `observe_capture_withholds_screenshot_on_password_signals_without_secure_elements`, `android_sidecar_observe_and_fill_secret_propagate_actual_platform_to_policy_and_secret_scope`, `wait_for_polls_through_explicit_transient_transition_and_fails_closed_on_hard_curtains`, `sidecar_wait_stable_fails_closed_on_curtained_receipt_or_host_curtain`).
  - `goat2-host-screen`: 3/3 new regression tests failed before fixes (`tier_b_android_premasked_gray_png_without_viewport_is_preserved_and_overpainted_black`, `fill_secret_omitted_mode_defaults_to_text_for_ref_target_and_android_devices`, `wait_stable_refuses_under_device_curtain`).
  - `goat2-host-device`: 1/1 new regression test failed before fixes (`native_wait_stable_never_settles_on_curtained_or_locked_empty_frames`).
- **Green verification observed on code tip `556892f18012f702a812975dfa4ad0ba0a2ed0cf`** (`CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4`):
  - `cargo test -p goat2-phone --lib` -> `ok. 92 passed; 0 failed; 0 ignored` (on `86fc5cefb9f`, unchanged in `dd4b6607442`..`556892f1801`).
  - `cargo test -p goat2-host-screen --lib` -> `ok. 541 passed; 0 failed; 1 ignored` (on `556892f1801`).
  - `cargo test -p goat2-host-device --lib` -> `ok. 304 passed; 0 failed; 1 ignored` (on `86fc5cefb9f`, unchanged in `dd4b6607442`..`556892f1801`).
  - `cargo fmt --check` -> exit 0.
  - `cargo clippy -p goat2-phone -p goat2-host-screen -p goat2-host-device --all-targets -- -D warnings` -> exit 0.
  - `node scripts/check-discipline.ts` -> `discipline: 0 finding(s)`.
  - `.dSYM` count in `target/debug/deps/` -> `0`.
- **Independent review (reported by `gpt-6.1-terra` C-Gate Round 5 on `556892f18012f702a812975dfa4ad0ba0a2ed0cf`)**: PASS, `P0 = 0`, `P1 = 0`.
- **NOT RUN**: `cargo test --workspace` (prohibited by local resource guard), real physical/emulator/simulator end-to-end phone runs, cross-platform full CI (runs post-PR/merge).

## Open Gaps
- Companion sidecar updates emitting explicit `viewportWidth`/`viewportHeight`/`scaleFactor`, `transientTransition: true`, and `capabilities.foregroundBinding: true` land separately in the sidecar repository; older sidecars without explicit viewport metadata or `foregroundBinding` fail closed by design.
