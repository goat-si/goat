# Desktop CUA Reliability and Safety (PRD Part 4)

- **Date:** 2026-12-13
- **Branch:** `goat/6f203976` (base `origin/goat2` @ `f5ffafa7251`)
- **Class:** C4 (desktop computer use safety, macOS native Accessibility & ScreenCaptureKit helper, process ownership, MCP read-only/compact ceilings, ephemeral capture, native recording)
- **Status:** Phase C (Check) — implementation complete, verification green, entering Dual C-Gate review

## Scope & Hard Invariants

1. **Strictly Public OS APIs Only**:
   - Replaced dynamic window-ID lookup in `apps/desktop/native/computer-use-helper/WindowAXSystem.swift` with strictly public `CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID)` + `kAXPositionAttribute`/`kAXSizeAttribute`/`kAXTitleAttribute` + `AXUIElementGetPid` bijective matching (`WindowAXWindowMatch.swift`).
   - Zero private window-server or AX SPIs anywhere in Swift or Rust; enforced automatically by `nm -u` and source audits in `scripts/test-computer-use-helper.sh` and verified on compiled Rust test binaries.
2. **macOS AX Reliability, Process Ownership, Display Guards & Observer Sync**:
   - **AX structured text read**: public `AXUIElementCopyAttributeValue` + `AXUIElementCopyParameterizedAttributeValue` in `AXReliability.swift` + `crates/goat2-host-cua/src/cua/desktop/ax_text.rs`, bounded to 64 KiB, fail-closed on `AXSecureTextField` role/subrole, secure ancestors (depth <= 32), and OS secure input.
   - **Silent `AXValue` readback detection**: `ax_text.rs` + `engine/reliability.rs` (`verify_set_value_readback_locked`) detects when `set_value` returns `Confirmed`/`Unverifiable`/`Partial`/`SuspectedNoop` without updating a non-secure target field, downgrading proven unchanged silent drops to Tier 2 `Refused` (`ax_value_not_applied`, `Effect::NotSent`, PII-zero static evidence) while promoting readback-verified writes to `Confirmed`.
   - **Element recovery**: `element_recovery.rs` + `engine/reliability.rs` (`try_recover_stale_element_locked`, `reprepare_recovered_input_locked`) performs bounded 1-shot recovery on pre-dispatch `NotSent` stale refusals (`!effect_started && !possible_commit`), requiring unique matches per tier, forbidding frame fallback on repeated `(role, name)` siblings, and re-running full input/secure/menubar/clipboard guards before retry.
   - **Menubar AX shortcuts**: `AXReliability.swift` (`AXMenubarShortcuts`) + `menubar_shortcuts.rs` + `guards/shortcuts.rs` (`menubar_refusal`) decodes public `AXMenuItemCmdModifiers` (including inverted bit 3 `NoCommand`) and virtual keys, caching per `BoundWindow` so synchronous input guards enforce app-specific destructive shortcuts above the static OS shortcut floor.
   - **`libproc` `PidOwnership`**: public Darwin `proc_pidinfo(PROC_PIDTBSDINFO)` + `proc_pidpath` in both `PidOwnership.swift` (wired into `HostIdentity`, `Frames`, `NativeRecording`) and `crates/goat2-host-cua/src/cua/pid_ownership.rs` (wired into `engine/observe.rs`, `native_recording.rs`, `goat2-host-cli` `snapshot`), enforcing UID/RUID match, bounded depth <= 32, cycle detection, and post-parent child re-read fencing.
   - **Stage Manager / `<1280pt` display guard**: public `CFPreferencesCopyAppValue("GloballyEnabled", "com.apple.WindowManager")` + `CGGetActiveDisplayList`/`CGDisplayBounds` in `DisplayLayoutGuard.swift` + `display_guard.rs`, wired into `engine/observe.rs` (advisory warnings by default, fail-closed refusal when `strictDisplayGuard: true`) and CLI `snapshot`.
   - **`AXObserver` sync**: public-API `WindowAXSystem` + optional `AXWindowMiniaturized`/`AXWindowDeminiaturized`/`AXMainWindowChanged` in `WindowAXObserver.swift` + background-CFRunLoop `OverlayAXWindowSync` in `Overlay.swift`.
3. **Snapshot Delta, MCP Flags, Native Recording, Esc Cancel Overlay & Ephemeral Final Screenshot**:
   - **`snapshot --since` delta**: `snapshot_delta.rs` + `engine/observe.rs` + `desktop/observe/run.rs` + `goat2 computer-use snapshot --pid <pid> --window-id <id> [--since <id>] [--compact] [--read-only]` (`crates/goat2-host-cli`). Scoped by `(thread_id, pid, window_id, snapshot_id)`, recorded post-privacy and post-scrubbing, 1 MiB cap, `expired`/`pruned`/`unknown` tombstones, partial reads omit `removed`/`unchanged`.
   - **`--compact` / `--read-only` MCP flags**: enforced in Swift `McpRelay.swift` / `McpNativeSession.swift` / `AgentSessions.swift` (never forwarded to external `cua-driver` argv; fail-closed on malformed/duplicate-key/missing-id frames, strict default-deny allowlist blocking `run_steps` & mutating `menu_bar_extras`, `tools/list` filtering) AND in Rust `CuaDriver` (`launch.rs`, `start.rs`, `stdio_start.rs`, `embedded_start.rs`, `calls.rs` gating `call_raw`, `call_envelope`, and `call_host_type_secret`) + `manifest::read_only_capability_manifest`.
   - **`SCRecordingOutput` native recording**: `@available(macOS 15.0, *)` inner class behind macOS-13-safe facade in `NativeRecording.swift` + `native_recording.rs` + `engine/reliability.rs` + `service_manager.rs`. Helper-owned `0700` dir (`O_NOFOLLOW`/`fstat`/`realpath`) + CSPRNG subdir (`mkdir` fail-closed) + `unlinkat` after `lstat`, 200ms privacy/lock/secure-input/cap watchdog, auto-abort+unlink on `shutDown()`, `PrivateModeWatch`, `stop_for_disabled`, `emergency_stop_all`, `on_session_lock`, `shutdown`.
   - **`Esc` cancel overlay**: `OverlayOrder.swift` (`OverlayStatusCopy`, `OverlayCancelBannerState`) + `Overlay.swift` honest panic-chord pill copy (`⌘⇧Esc`) refreshed on `escapeAvailable` changes and non-blocking `Stopping…` banner (0 ms delay on `personStop` and `confirmHidden`).
   - **Ephemeral final window screenshot**: `Frames.swift` (`captureEphemeralFrame`) + `ephemeral_screenshot.rs` + `desktop/observe/run.rs` (`ephemeral: true` skipping `observations.index`, `bound.screenshots`, `bound.latest_screenshot`, `last_screenshot_hash`) + `engine/reliability.rs` (`capture_ephemeral_final_screenshot` / `take_ephemeral_screenshot`), purged on consume/TTL/turn-end/refusal/stop/lock/shutdown.
4. **Non-Overlap & Ratchet Invariants**:
   - Zero edits to `crates/goat2-host-core/src/` (net lines = 0 <= 0).
   - Zero overlap with PR #5852 (`guards/open_file.rs` and `desktop/launch.rs` untouched).
   - Clean-room hygiene verified across all touched files.

## Audit & Review Log

- 2026-12-13: Phase P plan written; Dual A-Gate reviews (`antigravity / gemini-4-neon`, `full-access`) completed and all P0/P1 findings folded into Phase B implementation.
- 2026-12-13: Phase B completed across Swift helper (`apps/desktop/native/computer-use-helper/`), Rust CUA (`crates/goat2-host-cua/`), and Rust CLI (`crates/goat2-host-cli/`).

## Verification Proofs (Pre-C-Gate)

- `bash scripts/test-computer-use-helper.sh`: **PASS** — 15 Swift test suites (407 checks) + full helper compile (`-O -target arm64-apple-macos13.0`) + `nm -u` private SPI audit (0 private symbols) + source audit (0 forbidden references).
- `cargo fmt --check`: **PASS**.
- `cargo clippy -p goat2-host-cua -p goat2-host-cli --all-targets -- -D warnings`: **PASS** (0 warnings, 0 errors).
- `cargo test -p goat2-host-cua`: **PASS** (911 passed, 0 failed).
- `cargo test -p goat2-host-cli`: **PASS** (112 passed, 0 failed).
- `cargo check --workspace --all-targets --locked`: **PASS**.
- `nm -u target/debug/deps/goat2_host_cua-*`: **PASS** (0 private SPI symbols).
- `ls target/debug/deps/*.dSYM | wc -l`: `0`.
- `pnpm run check:ratchets`: **PASS** (`rust-file-lines-over-1000`: 133/134, `rust-production-unwrap-expect`: 1943/1943, 0 regressions).
- `git diff --stat HEAD -- crates/goat2-host-core/src/`: empty (0 lines touched).
- `NOT RUN:` `pnpm -r typecheck` / `check:i18n` (no TypeScript/UI/i18n files modified).
