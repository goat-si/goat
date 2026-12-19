# Android Phone Use transient transitions: `privacy_curtain_active` / `policy_denied` (#6580) and `surface_metadata_invalid` (#6602)

## Goal
Ordinary Android in-app transitions (opening subpages, bottom sheets/dialogs, launching apps, pressing Back) no longer fail `waitStable` with `privacy_curtain_active`, poison later steps of the same cell with opaque `policy_denied`, or fail an immediate post-tap `observe` with `surface_metadata_invalid`, while keeping real `FLAG_SECURE`, lock-screen, password-field, and protected-app fail-closed protections intact.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `ab2291cd87bcc0dab4df13f7286527e4ef586288` (2026-12-19).
- Observed now on a live Android emulator via `agent-iphone` sidecar (`v0.1.0-alpha.18`):
  - Phase 1 (0–450 ms after tap/sheet/Back): sidecar returns confirmed `observe` with `privacyCurtainActive: true`, `secureScreenDetected: true`, `surfaceAttested: false`, `transientTransition: false`, `locked: false`, `hasPasswordField: false`, and `curtainSignals.platform` containing only `s3SecurityScanIncomplete: true` and/or `s1ForegroundBracketMismatch: true` while every hard S1/S2/S3/S4 flag (`s1WindowManagerFlagSecure`, `s1DexWindowSecure`, `s1DexSecureWindowPackages`, `s2KeyguardOrBiometric`, `s3OmittedPasswordNode`, `s4BlackFrameWhileDisplayOn`) is `false` / empty.
  - Phase 2 (~450–1000 ms during animation): sidecar refuses `observe` with `errorCode: "policy_denied"` and `detail.error: "policy denied (window_offscreen_transition): active_window_bounds_exceed_viewport_tolerance"`.
- Inferred from code:
  - [state.rs](../../../crates/goat2-phone/src/adapter/state.rs) rejected Phase 1 immediately as `surface_metadata_invalid` without bounded transition retry (#6602) and blocked Phase 1 before `wait_until_stable` could classify it.
  - [wait.rs](../../../crates/goat2-phone/src/wait.rs) classified Phase 1 as `HardCurtain` and aborted `wait_until_stable` on `window_offscreen_transition`.
  - [refusal.rs](../../../crates/goat2-phone/src/refusal.rs) and [phone_engine_refusals.rs](../../../crates/goat2-host-screen/src/screen/phone_engine_refusals.rs) flattened `errorCode: "policy_denied"` with embedded `(window_offscreen_transition)` to opaque `policy_denied`.

## Decisions
- Combined #6580 and #6602 into one PR because both share the same root cause and edit the same transition classification and retry paths in [state.rs](../../../crates/goat2-phone/src/adapter/state.rs) and [wait.rs](../../../crates/goat2-phone/src/wait.rs).
- Fail-closed C4 allowlist: only classify an unattested curtain frame as a retryable transition when top-level `locked == false`, `hasPasswordField == false`, `DenylistPolicyGuard` allows the foreground app, `detect_sensitive_surface_leak_excluding_unattested` finds zero leaks or malformed metadata, every hard security signal key (including nested `"locked"`, S1/S2/S3/S4, `customPinKeypad`, `tierBMaskUnresolvable`) is explicitly `false`/empty, and the strict Android scan-transition signal (`s3SecurityScanIncomplete` or `s1ForegroundBracketMismatch`) is present.
- Normalize embedded `policy denied (window_offscreen_transition)` only from an authoritative allowlist (`extract_embedded_policy_subcode`), never overriding a non-empty `detail.code` with free-form `error`/`reason` text.
- Bound `observe_sidecar_with_transition_retries` (at most 4 retries, 200 ms spacing) and fence against host `PrivacyCurtainGate` activation and ABA transitions via a pre-loop `initial_curtain` snapshot checked before every retry dispatch and after every capture.
- Cell continuation rule after a curtain clears: a `NotSent` refusal leaves the phone unmodified, so the same cell may continue only after a fresh, attested, clear `observe()` (or `waitStable()` observing consecutive clear frames); retryable transition frames never clear taint, never settle `waitStable`, and never match `waitForText`.
- `#6588` (iOS attachment preview) assessment: shared policy code does not denylist iOS QuickLook bundles; our shared `window_offscreen_transition` preservation covers `#6588` only if iOS emits that transient refusal, whereas a settled `QLPreviewController` refusal requires separate iOS-side investigation (out of scope here).
- Out-of-repo `agent-iphone` sidecar changes needed (not edited here): set `transientTransition: true` for S3-scan-incomplete/S1-bracket-mismatch without hard security flags, emit structured `errorCode: "window_offscreen_transition"`, and tolerate animating Android bottom-sheet/dialog window bounds.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/6580-6602-android-transitions` | Android Phone Use lane | `crates/goat2-phone/src/{adapter,guards,refusal,wait,wait_tests,lib}.rs`, `crates/goat2-host-screen/src/screen/phone_engine_{refusals,support,support_tests,waits}.rs` | `426835ef22de26e5b109b493fad323cc11992f7a` (2026-12-19, pre-devlog commit) |

## Verification Proofs
- Red-first unit tests failed before the fix (`left: "policy_denied", right: "window_offscreen_transition"` in `goat2-host-screen`; `left: Refused ("privacy_curtain_active"), right: Confirmed` in `goat2-phone`).
- Observed now (combined verification on `48f6f323c6` containing `426835ef22`):
  - `cargo test -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --lib -- ...` -> `goat2-phone`: 105 passed, 0 failed; `goat2-host-screen`: 104 passed, 0 failed (including `sidecar_observe_retry_fails_closed_on_host_curtain_activation_and_aba_toggle`, `wait_until_stable_rides_out_android_s3_scan_and_offscreen_transition_but_blocks_hard_security`, `sidecar_observe_transition_retry_allows_proven_transition_and_rejects_leaks_and_protected_apps`).
  - `cargo clippy --no-deps -p goat2-host-device -p goat2-phone -p goat2-host-screen -p goat2-host-ports --all-targets -- -D warnings` -> 0 warnings, exit 0.
  - Live Android emulator runs through `screen.phone()` against scratch `goat2-host`:
    - #6602 tight tap -> immediate `observe()` -> Back -> immediate `observe()` loop across launcher and Gmail: 16/16 calls `confirmed`, 0 `surface_metadata_invalid`.
    - #6580 multi-step `openApp` -> `waitStable` -> `observe` -> `tap` -> `waitStable` -> `observe` -> `press("back")` -> `waitStable` -> `observe` in `com.android.settings` (11/11 calls `confirmed`) and `si.goat.goat2.native` (12/12 calls `confirmed`), 0 `privacy_curtain_active` and 0 `policy_denied`.
  - `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- Independent C4 security review: Round 1 (`CHANGES_REQUESTED`, 1 P1 + 2 P2s) -> Round 2 **APPROVED** on `426835ef22` with 0 findings.
- `NOT RUN:` full `cargo test --workspace`, iOS simulator verification for `#6588`, CI workflows (deferred during merge freeze; coordinator adds `ci:*` labels).

## Open Gaps
- Companion `agent-iphone` sidecar updates (structured `window_offscreen_transition`, `transientTransition: true` for scan-incomplete transitions, animating Android sheet bounds tolerance) remain in the `agent-iphone` repo.
- Ready for coordinator CI labeling and merge after freeze lifts.
