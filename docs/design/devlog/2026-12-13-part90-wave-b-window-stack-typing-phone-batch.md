# 2026-12-13 — PRD Part 90 Wave 90-B (`G-06`, `H-08`, `G-11`)

- **Base SHA:** `6deac2c68d7dbdcfa4efb0bd3cff904731d6bebc` (`goat2`, clean non-overlapping sibling to Wave 90-A PR #5907)
- **Scope:**
  1. **`G-06` Live Window-Stack Safety & 3-Surface `cell_halted_by` Interlock:** fail-closed `check_desktop_target_safe` against live window z-order, occlusion, excluded/protected apps, host-owned windows, secure input, and private browsing surfaces; step-by-step re-verification across composite primitives; peer/excluded window metadata redaction; `cell_halted_by` + `halt_lift` interlock across App, Tab, and Phone surfaces.
  2. **`H-08` Cross-OS `<= 32` UTF-16 Echo-Paced Chunked Typing & PID Refcount Delayed AX Release:** surrogate-pair-safe `<= 32` UTF-16 code-unit chunking across desktop (`goat2-host-cua`), phone (`goat2-phone`), and macOS Swift helper (`AXReliability.swift`); PID-refcounted delayed AX lease pool (`ax_refcount.rs`, `AXPidRefcountPool`); strictly public OS APIs ONLY (**REJ-06**, zero private SkyLight/CGS/SLPS/`_AXUIElementGetWindow` symbols).
  3. **`G-11` `phone_batch` Atomic Phone Action Batching:** bounded `1..=16` step `phone_batch` execution in `goat2-contracts`, `goat2-host-screen`, `goat2-host-ws`, and `goat2-screen-cell/src/prelude.js` with INV-4 recursive remote step validation, forced `stopOnFailure = true`, immediate abort on taint/`taint_abort`, guard refusal, `stale_snapshot`, control epoch loss, `app_switched`, or peer disconnect, returning per-step receipts without swallowing refusals.

## Strict Invariants Preserved

- `crates/goat2-host-core/src/`: **0 lines changed** (net prod lines `<= 0`).
- `apps/mobile/`: **0 lines changed**.
- Wave 90-A PR #5907 non-overlap: **0 overlapping files** (`observe.rs`, `stop.rs`, `cua/engine/tests.rs`, `macos_diagnostics.rs`, `cua/status.rs`, `settings.rs`, `phone_policy.rs` all untouched).
- **REJ-06 Zero Private SPI:** verified via `nm -u` on both the compiled macOS `computer-use-helper` binary (`scripts/test-computer-use-helper.sh`) and compiled `goat2-host-cua` test binary (0 private symbols).

## Architecture & Key Changes

### G-06: Live Window-Stack Safety & 3-Surface Interlock
- `crates/goat2-host-cua/src/cua/desktop/window_stack.rs` + `window_stack_probes.rs` + `window_stack_tests.rs`:
  - `check_desktop_target_safe` with `DeliveryMode::{BackgroundElement, CoordinateOrForeground, Keyboard}`, `RedactedWindowSummary`, and redacted `LiveWindowRecord` `Debug` output (no foreign PID, bundle ID, or window title leaks).
  - Strictly public OS probes (`SystemLiveWindowStackProbe`):
    - macOS: `CGWindowListCopyWindowInfo`, `CGPreflightScreenCaptureAccess`, `libproc` (`inspect_live_pid`), and public CoreFoundation (`CFURLCreateFromFileSystemRepresentation`, `CFBundleCreate`, `CFBundleGetIdentifier`) with `kCGWindowOwnerName` fallback, cached per PID per snapshot.
    - Windows: Win32 `EnumWindows`, `IsWindowVisible`, `IsIconic`, `DwmGetWindowAttribute(DWMWA_CLOAKED)`, and `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `QueryFullProcessImageNameW`, cached per PID.
    - Linux: `PlatformDriverOwned` delegating stacking to the platform driver while enforcing target baseline guards.
  - Skips only GOAT's own non-interactive cursor overlay (`overlay_window_ids`, `overlay_pid`, or host-owned exact `si.goat.goat2{,.dev,.nightly}.computer-use` bundle) while keeping the interactive main GOAT desktop app window blocked.
  - Computes frontmost window on `target_win.layer` so macOS Menubar/Control Center (`layer 24/25`) never shadow `layer 0` frontmost excluded/private apps in `Keyboard` mode.
  - Handles `window_points`, Windows/Linux `snapshot_id` screenshot-pixel scaling, and global screen coordinates without double-offsetting; off-screen `BackgroundElement` still fails closed on dead target PID, unverified browser under private mode, and elevated security prompts.
  - `TestPassthroughWindowStackProbe` is strictly `#[cfg(test)]`; production builds always instantiate `SystemLiveWindowStackProbe`.
- `crates/goat2-host-screen/src/screen/child/tab_call.rs` + `halt_interlock_tests.rs` + `crates/goat2-host-screen/src/screen/child/phone_call.rs`:
  - Wired `cell_halted_by` check and `*cell_halted_by = Some(call_id); *halt_lift = None;` across App, Tab, and Phone (setting halt on Tab ONLY when `body.error` is present and `may_have_landed == true`, never on committed writes or `nothingSent` refusals).
- `apps/desktop/native/computer-use-helper/HelperSafety.swift` + `tests/HelperSafetyTests.swift`:
  - Added Swift `HelperSafety.checkDesktopTargetSafe` with redacted peer metadata and unreadable browser title fail-closed checks.

### H-08: `<= 32` UTF-16 Surrogate-Safe Chunked Typing & PID Refcount Delayed AX Release
- `crates/goat2-host-cua/src/cua/desktop/chunked_typing.rs` + `chunked_typing_tests.rs` + `crates/goat2-host-cua/src/cua/engine/wave90b.rs` + `wave90b_tests.rs`:
  - Surrogate-pair-safe `split_utf16_chunks` (`<= 32` UTF-16 code units, bounded by `MAX_TYPING_CHUNKS`), stripping `replace: true` after chunk 0, refusing secure fields/secure input before chunk 0, re-checking `check_live_window_stack_locked` + stop/pause/deadline before every chunk, and returning `Effect::Unknown` (`type_text_incomplete`) on any failure after chunk 0.
- `crates/goat2-phone/src/chunked_typing.rs` + `crates/goat2-phone/src/adapter/input.rs`:
  - Surrogate-pair-safe `<= 32` UTF-16 chunked dispatch inside `send_live_input(LiveInputEvent::Text)` with RAII `ChunkedCancelTaintGuard` so mid-stream cancellation always marks the phone adapter tainted.
- `crates/goat2-host-cua/src/cua/desktop/ax_refcount.rs` + `ax_refcount_tests.rs` + `crates/goat2-host-cua/src/cua/engine/{activity_stop.rs,callbacks.rs,construct.rs,gate.rs,idle_reclaim.rs,reliability.rs,reliability_rpc.rs}`:
  - PID-refcounted delayed AX lease pool with warm reuse during rapid consecutive CUA steps, idle expiry + `evict_exited_or_reused` in `idle_reclaim.rs`, and `force_release_all()` on stop/lock/driver-drop without touching `stop.rs`.
- `apps/desktop/native/computer-use-helper/AXReliability.swift` + `WindowAXSystem.swift` + `McpRelay.swift` + `tests/AXReliabilityTests.swift`:
  - Added `UTF16Chunker` and `AXPidRefcountPool` wired into AX element acquisition and torn down via `AXPidRefcountPool.shared.forceReleaseAll()` on helper termination.

### G-11: `phone_batch` Atomic Phone Action Batching
- `crates/goat2-contracts/src/remote_phone.rs` + `remote_phone_tests.rs` + `crates/goat2-contracts/src/turn_item/sanitize.rs`:
  - Added `RemotePhoneMethod::Batch` (`ALL` 16 -> 17, `LiveAccessMode::Control`, `is_input = true`) with recursive INV-4 step validation (closed 10-method allowlist, per-step `arg_keys()`, `stopOnFailure: false` rejection, aggregate `timeoutMs <= REMOTE_PHONE_TIMEOUT_MAX_MS`) and `screen_call_verb("phone_batch") => "batch"`.
- `crates/goat2-host-ws/src/ws/peer/rpc.rs` + `peer_rpc_security_tests.rs`:
  - Excluded `RemotePhoneMethod::Batch` from detached run-to-end execution so peer disconnect cancels multi-step remote batches cleanly before the next step runs, verified with a `tokio::sync::Notify`-gated WebSocket disconnect test.
- `crates/goat2-host-screen/src/screen/{phone_port.rs,phone_remote.rs,phone_engine.rs,phone_engine_batch.rs,phone_batch_tests.rs,supervisor.rs,child/bindings.rs,child/phone_call.rs}` + `crates/goat2-screen-cell/src/prelude.js`:
  - Added `PhoneMethod::PhoneBatch` (`ALL` 19 -> 20, `is_effecting = true`), `needs_own_lease(Batch)`, `CallBudget::admit_n(steps.len() - 1)`, `phone.batch` surface + nested `obs.ref(...)` resolution in `prelude.js`, top-level `imageRef` propagation on in-batch `observe({ screenshot: true })`, per-step preflight guards (deadline, emergency stop/pause, privacy curtain, taint, mutation policy, collab, live control epoch, retired snapshot guard, foreground `app_switched`), and PII-free `batchSummary` on `taint_abort`.

## Review Audit Trail

- **Dual A-Gate (Plan Audit):**
  - Reviewer 1 (`codex / anthropic/claude-opus-5-5`): caught 11 P1 plan traps in Round 1 (delivery modes, unreadable browser titles, `TestPassthrough` cfg gating, chunk retries, echo PII, remote INV-4 recursive validation, remote batch disconnect cancellation, stale refs) and 1 remaining P1 in Round 2 (`ws/peer/rpc.rs` remote batch detach); all folded into build.
  - Reviewer 2 (`antigravity / gemini-4-neon`): caught `needs_own_lease`, `screen_call_verb`, `CallBudget::admit_n(steps - 1)`, `prelude.js` handle wrapper, `rust-file-lines-over-1000` headroom (`input.rs` at 999 lines), and `stop.rs`-free lifecycle hooks; all folded into build.
- **Dual C-Gate (Code Review, 2 Rounds):**
  - Round 1 (`5ad5053fd0`): Reviewer 1 (`codex / anthropic/claude-opus-5-5`) & Reviewer 2 (`antigravity / gemini-4-neon`) identified overlay self-blocking (`overlay_window_ids: &[]`), `bundle_id: None` in real probes, `phone_engine_batch.rs` missing top-level `imageRef`, and global coordinate double-offsetting — all fixed in `b21e9707b6`.
  - Round 2 (`b21e9707b6`): Reviewer 2 caught macOS Menubar/Control Center (`layer 24/25`) shadowing `frontmost_window_id` for `layer 0` apps; Reviewer 1 caught Windows `snapshot_id` screenshot-pixel coordinate scaling and off-screen `BackgroundElement` target PID-alive + private-browser fail-closed checks — all fixed with dedicated regression tests in the final commit.

## Fresh Verification Proofs

- `cargo fmt --check`: PASS
- `cargo clippy -p goat2-contracts -p goat2-phone -p goat2-host-cua -p goat2-host-screen -p goat2-host-ws -p goat2-screen-cell --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-contracts --lib`: PASS (160 passed, 0 failed)
- `cargo test -p goat2-phone --lib`: PASS (125 passed, 0 failed)
- `TMPDIR=/tmp cargo test -p goat2-host-cua --lib`: PASS (942 passed, 0 failed, 7 ignored; plus 19/19 Wave 90-B targeted tests on final head)
- `cargo test -p goat2-host-screen --lib`: PASS (663 passed, 0 failed, 1 ignored; plus 12/12 Wave 90-B targeted tests on final head)
- `cargo test -p goat2-host-ws --lib`: PASS (443 passed, 0 failed, 1 ignored; plus 2/2 Wave 90-B targeted tests on final head)
- `bash scripts/test-computer-use-helper.sh`: PASS (15 Swift test suites + full helper compile + `nm -u` 0 private SPI symbols + source 0 forbidden references)
- `nm -u` on compiled `goat2-host-cua` binary: PASS (0 private SkyLight/CGS/SLPS/`_AXUIElementGetWindow` symbols)
- `python3 scripts/check-layers.py --manifests`: PASS (65 crates, 0 without a layer, 0 layer violations)
- `pnpm run check:ratchets`: PASS (11,382 source files scanned; `rust-file-lines-over-1000` 132/134, `rust-production-unwrap-expect` 1942/1943, 0 unwired seams)
- `node scripts/check-discipline.ts 6deac2c68d HEAD`: PASS (`discipline: 0 finding(s)`)

## NOT RUN

- `NOT RUN: Windows native build and EnumWindows/QueryFullProcessImageNameW runtime tests (host is macOS; Windows probe compiles under #[cfg(target_os = "windows")] and coordinate scaling is unit-tested in window_stack_tests.rs).`
- `NOT RUN: Live interactive macOS WindowServer E2E against real 1Password/Safari Private/cursor overlay processes (covered by unit + fake-driver integration tests and macOS CFBundleCreate probe test).`
- `NOT RUN: Opt-in CI labels (ci:rust-test, ci:rust-full, ci:web, ci:mobile, ci:pen) — omitted per Merge Freeze instructions (0 ci:* labels, merge=false).`
