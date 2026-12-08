# Nightly .5 CUA & Browser SOTA Polish (`UI-P2`, `CUA-N1`, `BR-N1`)

## Goal
Land 3 targeted, SOTA polish fixes in `goat2` without regressing any security, redaction, or fail-closed invariant:
1. **`BR-N1`**: Zero-leak pre-paint subframe settle (`250ms` + 1 automatic retry) + parent-side opaque masking (`ownerShown=false`) for persistently churning non-sensitive third-party subframes during `screenshot()`, while keeping main-frame navigation and secret-fence-active tabs 100% fail-closed and cleanly classified as `transient_frame_navigation` (`retryable: true`).
2. **`UI-P2`**: Eliminate 60s lingering blank gray-dot desktop PiP cards after app quits — retain the dimmed last frame briefly and auto-dismiss unpinned stopped desktop cards after `1.5s` on `windowGone`/`stopped`, preserve pinned cards with a clear `"App closed"` label, and add immediate `NSWorkspace.didTerminateApplicationNotification` push in `Frames.swift`.
3. **`CUA-N1`**: Detect ghost windows (`ax_window_unresolved` / empty tree on off-screen `!is_on_screen` windows) during read-only `observe()`: safely rebind implicit app handles (`!explicit_window_id`) when the same PID has exactly one live on-screen window (retiring old tokens, bumping `epoch`, advancing `min_generation`, emitting `windowReplaced`), fail closed with `window_gone` + `candidateWindows` for explicit `windowId` or multi-window ambiguity, and keep all mutations (including implicit pre-observe) 100% fail-closed.

Note: `CUA-N2` (`ObservedIdentity::read()` / `click.rs`) lives in upstream `goat-cu` and is tracked as a separate upstream follow-up.

## Baseline & Audit Evidence
- Baseline commit: `5e589ef96d8` on `origin/goat2` (2026-12-08).
- Preflight (observed): `scripts/disk-preflight.sh` ok (981 GB free, kache 2.4.0); `pnpm check:ratchets` green (`rust-file-lines-over-1000` 240/250, `file-lines-over-1000` 15/15, `non-null-assertions` 320/320, `react-effect-hooks` 191/194, `prompt-budget` 18846/18846); `v1-lift.py --check` 0 problems; `check-discipline.ts` 0 findings.

## Decisions
- Keep every newly created or modified TS file strictly `<= 1000` lines (`file-lines-over-1000` ratchet is at 15/15) and every new Rust file `<= 1000` lines (`crates/goat2-host-cua/src/cua/desktop/window_replace.rs` extracted cleanly from `observe.rs`).
- Preserve `previewSessions.reason.windowGone` (`"The window is closed"`) for live/active cards and add `previewSessions.reason.appClosed` (`"App closed"`) across all 9 locales for pinned stopped desktop cards.
- Update `Bindings::learn` in `crates/goat2-host-screen/src/screen/child/bindings.rs` when `observe` returns `windowReplaced.toWindowId` to update `stored.binding.window_id` AND advance `stored.min_generation = seen`, rejecting stale pre-replacement generations so concurrent/queued mutations cannot hit the replacement window.
- Pass `noWindowReplace: true` from `prelude.js`'s mutation pre-observe (`ensureObserved()`) so mutations NEVER silently rebind onto a replacement window, and forward `candidateWindows` + `retryable` onto `ScreenError` / `RefusedResult` while syncing `app.windowId` / `app.hasWindow` on `windowReplaced`.
- Defer non-blocking P2 (`implicit_window_bindings` key aliasing on simultaneous explicit+implicit bind of the identical `(thread, pid, window_id)` in one thread) as a fix-forward to avoid wide `AppBinding` struct churn across unrelated crates.

## Local Independent Review (Pure Neon)
- **Round 1 (`REQUEST_CHANGES`)**: Found 3 blocking CUA-N1 issues (`ensureObserved` silent mutation retargeting `[P0]`, stale-generation `targetRef` resolution after `windowReplaced` `[P1]`, `prelude.js` dropping `candidateWindows`/`retryable` and stale `app.windowId` `[P1]`) plus 4 non-blocking P2/P3 polish items (`resolve_ghost_window` live non-AX non-eviction, `Frames.swift` in-flight completion race, `PreviewSessionPicture`/`Stack` `"stopped"` & pinned `closedAppCards` persistence, `Screencast.ts` post-settle control check & `pageAdapter.ts` remaining screenshot timeout).
- **Round 2 (`APPROVE`)**: All 3 blocking findings and 4 polish items resolved with dedicated regression tests (`cua_n1_prelude_guards_mutations_forwards_candidates_and_updates_window_id`, `cua_n1_window_replaced_advances_min_generation_and_rejects_stale_refs`, `no_window_replace_forces_fail_closed_even_on_single_live_replacement`, `live_on_screen_empty_canvas_window_is_not_falsely_treated_as_ghost`). Zero P0/P1 remaining.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_uip2_cuan1_brn1_polish` | Lane (Neon) | `UI-P2` + `CUA-N1` + `BR-N1` | ready for PR (2026-12-08) |

## Verification Proofs
- `RUST_TEST_THREADS=4 cargo test -p goat2-contracts -p goat2-screen-cell -p goat2-host-screen -p goat2-host-cua`: PASS (all unit & integration suites including 630 `goat2-host-cua`, 258 `goat2-host-screen`, 50 `review_regressions` in `goat2-screen-cell`, generated contracts schema parity).
- `cargo clippy -p goat2-contracts -p goat2-screen-cell -p goat2-host-screen -p goat2-host-cua --all-targets -- -D warnings`: PASS (0 warnings, 0 errors).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.
- `xcrun swiftc -typecheck -target arm64-apple-macos13.0 apps/desktop/native/computer-use-helper/*.swift` + `bash scripts/test-computer-use-helper.sh`: PASS (0 errors/warnings, 9/9 helper suites).
- `node --test apps/desktop/src/preview/CaptureRedaction.test.ts apps/desktop/src/preview/Screencast.test.ts`: PASS (52/52).
- `pnpm --filter @goat2/browser-helper test`: PASS (20 files, 123/123 tests including real Chromium).
- `pnpm --dir apps/web exec vitest run src/v1/seam/goat2/preview-sessions/PreviewSessionLiveFrames.test.tsx src/v1/seam/goat2/preview-sessions/PreviewSessionStack.test.tsx`: PASS (40/40).
- `pnpm --dir apps/web exec vitest run --project browser src/v1/seam/goat2/preview-sessions/PreviewSessionStackSurface.browser.test.tsx`: PASS (4/4 in real Chromium; screenshot inspected and uploaded to `pr-assets`).
- `pnpm -r typecheck`: PASS.
- `pnpm check:ratchets`: PASS (`rust-file-lines-over-1000` 240/250, `file-lines-over-1000` 15/15, `non-null-assertions` 320/320, `react-effect-hooks` 191/194, `prompt-budget` 18846/18846).
- `pnpm check:i18n`: PASS (9 locales, 7727 keys, 0 missing, 0 problems, 0 new hardcoded UI text).
- `python3 scripts/v1-lift.py --check`: PASS (0 problems).
- `node scripts/check-discipline.ts`: PASS (0 findings).
- NOT RUN: Full workspace `cargo test --workspace` and cross-platform Linux/Windows builds (delegated to `PR Fast Gate` CI).
- NOT RUN: Physical iOS/Android/USB/Simulator tests (explicitly out of scope per disjoint lane rules).

## Open Gaps
- Upstream `goat-cu` `CUA-N2` (`ObservedIdentity::read()` single-attribute fallback + `AXTextArea` focus fallback) — out of repo scope, tracked for upstream follow-up.
- Non-blocking P2 fix-forward: simultaneous explicit+implicit bind aliasing on identical `(thread, pid, window_id)` in `implicit_window_bindings`.
