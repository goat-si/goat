# 2026-12-10 — Lane G2-2: 3-Tier Redaction (`B033`, `D054`, `I045`/`I046`) & Unified `fillSecret`/`fillLogin`

- **Lane**: `G2-2` (`goat-si/goat` `goat2` Wave 1C)
- **Base**: `origin/goat2` (`08b12cd583010cf0ff7c891748e67a3029eddf47`)
- **Branch**: `goat2_v3hard-g22-3tier-redaction-fillsecret`
- **Class**: **C4** (security boundaries: secrets/credentials, zero-DOM capture/recording redaction, Tier A `HardDenied` SSOT, Tier B partial masking on desktop & phone, two-phase UDS `fill_secret`, host-only `type_secret`)

## 1. Plan & 4-Layer Vertical Wiring Table

| Slice | Core Logic | Contract / Wire | Host / Adapter / Cell | Defaults & Red-First Tests |
|---|---|---|---|---|
| **S1: Tier A `HardDenied` Sync** | `manifest.rs` (`PROTECTED_BUNDLE_IDS`, `EXCLUDED_BUNDLE_IDS`), `private_mode.rs`, `HelperSafety.swift` | 3-way SSOT (45 entries adding `com.apple.passbook`, `com.apple.wallet`) | `DisplayMaskPolicy::default_security`, `is_excluded_application`, Swift `defaultExcludedBundleIds` | `manifest.rs` unit tests + `scripts/test-computer-use-helper.sh` (`HelperSafetyTests.swift`) |
| **S2: Desktop `D054` Partial Masking** | `cua/engine/errors_redaction.rs` (`secure_input_owner_pid`, `focused_secure_covered`), `cua/engine/observe.rs` | Partial `redact_image_bytes` for focused `AXSecureTextField` in non-excluded bound app when `!basis_unknown_with_secure` and `redact_rects` covers every focused secure field | `CuaAppEngine::observe(capture=true)`: fail-closed `secure_input_active` on empty `redact_rects`, unknown/foreign secure-input PID, excluded app, or private title | `desktop_focused_secure_field_in_non_excluded_app_partially_redacts_rect_while_foreign_secure_input_refuses` |
| **S3: Browser `B033` Zero-DOM Redaction** | `apps/desktop/src/preview/pngRedaction.ts`, `apps/browser-helper/src/pngRedaction.ts`, `captureRedactionPage.ts`, `screenshotRedactionPage.ts` | Capture collects viewport/overflow-clipped CSS `DOMRect`s + DPR + iframe offsets and paints `#808080` host-side on PNG (`redactPng`); Recording renders `#808080` boxes inside single fixed `pointer-events: none` closed-`ShadowRoot` on `document.documentElement` with `WeakSet` tracking; remove `[contenteditable]` from `screenshotRedactionPage.ts` `FIELDS` | `CaptureRedaction.ts`, `RecordingRedaction.ts`, `Screencast.ts`, `AnnotationCapture.ts`, `screenshotRedaction.ts`, `pageAdapter.ts` | `contenteditable_innerhtml_has_zero_mask_attributes_during_capture_and_recording`, `secret_canary_in_contenteditable_is_masked_in_png_without_dom_mutation`, fail-closed invalid PNG / rect tests |
| **S4: Unified Secrets & `screen.app()` `fillSecret`/`fillLogin`** | `goat2-host-secrets/src/requests/fill.rs` (`use_app_secret`, `use_app_login`, `ZeroizingString`), `goat2-host-screen/src/screen/app_port.rs` (`AppMethod::FillSecret`/`FillLogin`, `AppCallCtx.secret_requests`) | `app_fill_secret`, `app_fill_login`, `CUA_DRIVER_SECRET_FILL_HOST_KEY` + `"type_secret"` wire call with `host_authority`, `dispatched: false` pre-type refund | `child/app_call.rs`, `child/app_batch.rs`, `child/cell_loop.rs` (`SecretVaultPolicy::Disabled`), `supervisor.rs`, `cua/engine/secret_fill.rs` (`browser_surface::guard` blocks web areas) | `app_fill_secret_and_fill_login_never_leak_canary_and_refund_on_pre_type_refusal`, web `OriginBound` refusal, browser surface refusal |
| **S5: Unified Phone Denylist, Two-Phase UDS & Tier B `phone_observe_image.rs`** | `goat2-phone/src/guards.rs` (`DenylistPolicyGuard::default_sensitive()`), `goat2-phone/src/protocol.rs` (`has_password_field`, `masked_regions`), `goat2-phone/src/sidecar.rs` (`prepare_fill_secret`, `commit_fill_secret`), `goat2-phone/src/adapter.rs` | `PhoneMethod::PhoneFillLogin`, `phone_remote.rs` INV-4 blocks `PhoneFillLogin` over Pen 2, `phone_observe_image.rs` Tier B partial PNG redaction over `maskedRegions` covering all `el.is_secure` | `phone_engine.rs` (`host_secret_fill` enabled by default for local authenticated UDS), `phone_engine_handlers.rs` (`handle_fill_secret`, `handle_fill_login`), `cell_loop.rs` | `phone_observe_image_allows_tier_b_redacted_png_and_blocks_tier_a_curtain`, `default_denylist_blocks_passwords_and_passbook`, two-phase UDS refund & canary tests |

## 2. Scope & Coordination Boundaries

- `crates/goat2-screen-cell/src/prelude.js`: untouched in `G2-2` per dispatch prompt & research-thread (`thr_dbf60d785e9d89894e73a6e0c003930a`) sync to prevent merge conflict with `G2-1` (`prelude.js:1344-1378`); JS surface exposure (`fillSecret`/`fillLogin` on `screen.app()` and `fillLogin` on `screen.phone()`) deferred to `G2-4` / post-`G2-1`.
- `scripts/ratchets.json`, `apps/web/src/bot-home/*`, `apps/web/src/v1/*`, `G2-1` files, `G2-3` files, `egressGuard.ts`, `upload_guard.rs`: untouched.
- `goat.9` `pinned-tool-names.json`: kept green (host handles unknown/unsupported `"type_secret"` cleanly on `goat.9` until `G2-4` bumps pin to `goat.10`).

## 3. Audit & Verification Log

### Pre-review verification (local HEAD)
- `scripts/disk-preflight.sh`: PASS (846 GB free, kache 2.4.0 ok)
- `bash scripts/test-computer-use-helper.sh`: PASS (9/9 Swift suites, `HelperSafetyTests.swift` 132 checks)
- `pnpm --filter @goat2/desktop typecheck`: PASS
- `pnpm --filter @goat2/desktop test`: PASS (all desktop tests including `CaptureRedaction.test.ts` and `Screencast.test.ts`)
- `pnpm --filter @goat2/browser-helper test`: PASS (24/24 test files, 157/157 tests including real headless Chromium `B033` `contenteditable` zero-DOM-mutation + host PNG redaction test)
- `pnpm -r typecheck`: PASS (44/44 workspace projects)
- `pnpm check:ratchets`: PASS (0 regressions, `scripts/ratchets.json` untouched)
- `python3 scripts/v1-lift.py --check`: PASS (`1571 lifted, 228 bridges, 68 externals, 0 problems`)
- `cargo fmt --all --check`: PASS
- `cargo test -p goat2-host-secrets --lib`: PASS (including `app_secret_and_app_login_enforce_scope_refund_and_redacted_debug`)
- `cargo test -p goat2-phone --lib`: PASS (80/80, including `default_denylist_blocks_passwords_passbook_wallet_and_allows_settings`, `two_phase_uds_fill_secret_prepares_before_resolving_and_scrubs_receipt`, `sidecar_observe_and_open_app_enforce_default_denylist`)
- `cargo test -p goat2-host-screen --lib`: PASS (412/412, including `phone_observe_image_allows_tier_b_redacted_png_and_blocks_tier_a_curtain` and `methods_match_the_prelude_export_list`)
- `cargo test -p goat2-host-cua --lib`: PASS (761/761, including `observe_screenshot_blacks_out_secure_field_pixels_at_retina_2x_and_jpeg_downscale` and `app_fill_secret_and_fill_login_never_leak_canary_and_refund_on_pre_type_refusal`)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings, 0 errors)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- `NOT RUN:`: Live `cua-driver` `goat.10` binary and live `agent-iphone` `AI-4` sidecar binary E2E (pending Wave 3 pin bump in Lane G2-4; tested against synced wire-contract mock drivers/UDS daemons).

### Independent Review (Codex `gpt-6.1-terra`, `xhigh`)
- **Round 1** (`8f24f4f73396d8375ee6f1b4792cce519a1ad8ad`, thread `thr_1aed3c390a56c2c93601a59c2ceaf2b6`): BLOCKING (5 P1s, 2 P2s). All 5 P1s and P2-2 fixed with RED-first regression tests:
  - **P1-1 (Desktop PNG pre/post capture geometry freeze)**: Added `captureFrozen` geometry snapshot, expanded `MutationObserver` + `scroll`/`resize` listeners in `apps/desktop/src/preview/captureRedactionPage.ts`, and host-side `<= 0.5px` pre/post geometry drift check in `apps/desktop/src/preview/CaptureRedaction.ts` failing closed with `PreviewCaptureRedactionError("verification-mismatch", { subreason: "mask-broken" })`. Verified via new `apps/desktop/src/preview/CaptureRedactionFreeze.test.ts` (moved element, vanished element, scroll shift, host-side drift).
  - **P1-2 (Top-layer `<dialog>.showModal()` / `[popover]` live JPEG & recording coverage)**: Promoted closed-`ShadowRoot` live overlay host to the Chromium top layer via `popover="manual"` + `showPopover()` (re-promoted on `apply()`/`showOwner()`) with fail-closed `verify()` when any sibling `:modal, :popover-open` exists without `:popover-open` overlay, plus `frozenGeom` pre/post check in `apps/browser-helper/src/screenshotRedactionPage.ts` and `apps/desktop/src/preview/captureRedactionPage.ts`. Verified in real headless Chromium (`apps/browser-helper/test/securityHardening.test.ts`) with 0 leaked bright-red pixels in both `screenshot` PNG and decoded `live_frame` JPEG.
  - **P1-3 (Phone sidecar fresh foreground verification & fail-closed on unknown/change)**: Added `fail_closed_on_unknown: true` to `DenylistPolicyGuard::default_sensitive()` (`crates/goat2-phone/src/guards.rs`), `act_with_foreground`/`batch_with_foreground` (`crates/goat2-phone/src/sidecar/secret_fill.rs`), and `verify_sidecar_mutation_foreground` (`crates/goat2-phone/src/adapter.rs`) probing live foreground on mutating sidecar calls (after `control_locked` and `no_active_snapshot` validation) and binding `expectedForegroundBundle` on device. Verified via `p1_3_stale_foreground_switch_to_denied_app_and_unknown_bundle_refuse_mutating_actions` in `crates/goat2-phone/src/secret_fill_tests.rs`.
  - **P1-4 (Phone screenshot contradictory/malformed metadata bypass)**: Hardened `crates/goat2-host-screen/src/screen/phone_observe_image.rs` to fail closed on `elementsMalformed: true`, malformed `hasPasswordField`/`maskedRegions`, `hasPasswordField: true` with empty/missing `maskedRegions`, and `hasPasswordField: false` with non-empty `maskedRegions`, while still applying host pixel blackout when `elements: []` + `hasPasswordField: true` + valid `maskedRegions`. Verified with 4 RED-first assertions in `tier_b_tests`.
  - **P1-5 (Desktop `secret_fill.rs` free-form substring refund)**: Removed free-form `isError`/RPC-message substring heuristics in `crates/goat2-host-cua/src/cua/engine/secret_fill.rs`; refunds strictly on JSON-RPC `-32601` (`MethodNotFound`), `dispatched == Some(false)`, host `status == "not_started"` (`dispatched != Some(true)`), or structured `effect == "refused"` with known `PRE_TYPE_REFUSAL_CODES` (`dispatched != Some(true)`). Verified via Case 6 test in `crates/goat2-host-cua/src/cua/engine/tests/secret_fill_tests.rs`.
  - **P2-2 (Phone fill settlement error priority)**: Prioritized `outcome` before recorded reply in `handle_fill_secret`/`handle_fill_login` (`crates/goat2-host-screen/src/screen/phone_engine_handlers.rs`), returning `Effect::Unknown` (`"secret_settlement_failed"`) if post-fill settlement fails after an effect may have landed.
  - **P2-1 (Non-blocking note)**: `serde_json::Value` serialization in RPC transport allocates ordinary `String`s on the wire boundary while host `SecretValue`/`AppLoginSecret`/`ZeroizingString` wipe held buffers on drop.

### Post-R1 Verification (fresh runs before R2)
- `scripts/disk-preflight.sh`: PASS (823 GB free, kache 2.4.0 ok)
- `pnpm --filter @goat2/desktop typecheck && pnpm --filter @goat2/desktop test`: PASS (1408 passed, 0 failed, 6 skipped; includes `CaptureRedactionFreeze.test.ts`)
- `pnpm --filter @goat2/browser-helper typecheck && pnpm --filter @goat2/browser-helper test`: PASS (24/24 files, 158/158 tests; includes real headless Chromium P1-2 `<dialog>.showModal()` `live_frame` JPEG + `screenshot` PNG test)
- `cargo fmt --all --check`: PASS
- `cargo test -p goat2-host-secrets -p goat2-phone -p goat2-host-screen -p goat2-host-cua --lib`: PASS (`goat2-host-secrets`: 153/0, `goat2-phone`: 81/0, `goat2-host-screen`: 411/0/1 ignored, `goat2-host-cua`: 754/0/7 ignored)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings, 0 errors)
- `pnpm -r typecheck`: PASS
- `pnpm check:ratchets`: PASS (0 regressions, `scripts/ratchets.json` untouched)
- `python3 scripts/v1-lift.py --check`: PASS (`1571 lifted, 228 bridges, 68 externals, 0 problems`)
- `bash scripts/test-computer-use-helper.sh`: PASS (9/9 Swift suites, `HelperSafetyTests.swift` 132 checks)
- `find target/debug/deps -maxdepth 1 -name '*.dSYM' | wc -l`: `0`
- **Round 2** (`2797989f539bfd45954cadc236e9ffe4832a7a99`, thread `thr_1aed3c390a56c2c93601a59c2ceaf2b6`): P1-4 & P1-5 RESOLVED; P1-1, P1-2, P1-3, P2-2 follow-ups identified and fixed with RED-first tests:
  - **P1-1 R2 (A->B->A CSS animation / transform drift mid-capture)**: Added `freezeAnimations()`/`resumeAnimations()`/`animationsClean()` (`document.getAnimations()`) and a continuous `requestAnimationFrame` geometry sampler during `captureFrozen` in both `apps/desktop/src/preview/captureRedactionPage.ts` and `apps/browser-helper/src/screenshotRedactionPage.ts`. Verified via deterministic A->B->A and mid-capture running Web Animation tests in `apps/desktop/src/preview/CaptureRedactionFreeze.test.ts`.
  - **P1-2 R2 (Mid-recording `<dialog>.showModal()` & `[popover]` top-layer ordering)**: Replaced one-shot `promoteOverlayToTopLayer` with `knownTopLayer` tracking + synchronous `hidePopover(); showPopover()` topmost re-promotion triggered from `MutationObserver` (`childList`, `open`/`popover`/`style`/`class`/`hidden`), `beforetoggle`/`toggle` capture listeners, `rAF`, `apply()`, `showOwner()`, and `verify()` in both `captureRedactionPage.ts` and `screenshotRedactionPage.ts`, failing closed if re-promotion fails or any `:modal, :popover-open` element is not in `knownTopLayer`. Verified via `CaptureRedactionFreeze.test.ts` and real headless Chromium mid-session `[popover]` + `<dialog>.showModal()` tests in `apps/browser-helper/test/securityHardening.test.ts` (0 leaked bright-red pixels in decoded `live_frame` JPEG).
  - **P1-3 R2 (`send_live_input`, paced swipe per-event binding & capability negotiation)**: Added `SidecarTransport::live_input_with_foreground` & `supports_foreground_binding` (`crates/goat2-phone/src/sidecar/secret_fill.rs`), wired `send_live_input` & `swipe_with_options` (`crates/goat2-phone/src/adapter.rs`) to enforce fresh Tier-A foreground verification (`verify_sidecar_mutation_foreground`), send `expectedForegroundBundle` on every `live_input` event, re-verify live foreground on every `TouchMove` when the sidecar has not advertised `capabilities.foregroundBinding: true`, and support fail-closed capability negotiation (`with_require_device_foreground_binding(true)` -> `foreground_binding_unsupported`). Verified via `p1_3_r2_live_input_and_paced_swipe_enforce_foreground_binding_and_strict_capability` in `crates/goat2-phone/src/secret_fill_tests.rs`.
  - **P2-2 R2 (Partial login outcome after confirmed username)**: Tracked `username_landed` in `handle_fill_login` (`crates/goat2-host-screen/src/screen/phone_engine_handlers.rs`) so post-username password failure never returns `Effect::NotSent` (returns `Effect::Started` / `Effect::Unknown`) and post-username settlement failure always returns `Effect::Unknown` (`"secret_settlement_failed"`).

### Final Post-R2 Verification (final HEAD)
- `scripts/disk-preflight.sh`: PASS (814 GB free, kache 2.4.0 ok)
- `pnpm --filter @goat2/desktop typecheck && pnpm --filter @goat2/desktop test`: PASS (1410 passed, 0 failed, 6 skipped; includes all R1/R2 `CaptureRedactionFreeze.test.ts` tests)
- `pnpm --filter @goat2/browser-helper typecheck && pnpm --filter @goat2/browser-helper test`: PASS (24/24 files, 158/158 tests; includes real headless Chromium `<dialog>.showModal()` + mid-session `[popover]` `live_frame` JPEG + `screenshot` PNG tests)
- `cargo fmt --all --check`: PASS
- `cargo test -p goat2-host-secrets -p goat2-phone -p goat2-host-screen -p goat2-host-cua --lib`: PASS (`goat2-host-secrets`: 153/0, `goat2-phone`: 82/0, `goat2-host-screen`: 411/0/1 ignored, `goat2-host-cua`: 754/0/7 ignored)
- `cargo clippy --workspace --all-targets --locked -- -D warnings`: PASS (0 warnings, 0 errors)
- `pnpm -r typecheck`: PASS
- `pnpm check:ratchets`: PASS (0 regressions, `scripts/ratchets.json` untouched)
- `python3 scripts/v1-lift.py --check`: PASS (`1571 lifted, 228 bridges, 68 externals, 0 problems`)
- `bash scripts/test-computer-use-helper.sh`: PASS (9/9 Swift suites, `HelperSafetyTests.swift` 132 checks)
- `find target/debug/deps -maxdepth 1 -name '*.dSYM' | wc -l`: `0`
- `NOT RUN:`: Live `cua-driver` `goat.10` binary and live `agent-iphone` `AI-4` sidecar binary E2E (pending Wave 3 pin bump in Lane G2-4; tested against synced wire-contract mock drivers/UDS daemons). Non-blocking P2-1 (`serde_json::Value` wire serialization copies) deferred to follow-up.
