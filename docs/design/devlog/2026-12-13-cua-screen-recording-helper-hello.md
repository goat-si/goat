# 2026-12-13 — Reconcile macOS Computer Use Screen Recording helper preflight (#5637)

- **Issue:** `goat-si/goat#5637` (`[E2E-macOS] Computer use still reports Screen Recording not allowed after helper grant`)
- **Base SHA:** `6dce2d2c80b5` (`origin/goat2`)
- **Work class:** C3/C4 (macOS TCC permission attribution & helper-host protocol boundary)

## Root Cause

Settings › Computer use (`computer_use_permissions`) and `CuaAppEngine::readiness` probe grants in
`crates/goat2-host-cua/src/cua/status.rs::probe` by spawning the bundled/managed macOS helper
(`GOAT 2 Computer Use*.app`) in `--mcp` mode (`apps/desktop/native/computer-use-helper/McpRelay.swift::runMcp`),
which spawns `cua-driver` as a child process and calls `check_permissions`.

While `McpRelay.swift::runMcp` already ran `CGPreflightListenEventAccess()` directly inside the
disclaimed helper `.app` bundle (after `WindowServer.connect()` / `CGMainDisplayID()`) and sent
`inputMonitoring` in its stderr `hello` greeting (`HelperSafety.helloGreeting`), it omitted
`accessibility` (`AXIsProcessTrusted()`) and `screenRecording` (`CGPreflightScreenCaptureAccess()`).
On macOS 26.6.2 (25G83), the child `cua-driver` Mach-O binary can return a false-negative
`screen_recording: false` even when the helper `.app` bundle is granted in System Settings ›
Screen & System Audio Recording and `accessibility` reports `true`.

## Fix

1. **Swift helper (`apps/desktop/native/computer-use-helper/`)**:
   - Extended `HelperSafety.helloGreeting` (`HelperSafety.swift`) with optional `accessibility` and `screenRecording` booleans (omitted when `nil` for backwards compatibility).
   - Emitted non-prompting `AXIsProcessTrusted()` and `CGPreflightScreenCaptureAccess()` in `McpRelay.swift::runMcp` and `main.swift::runService`.
   - Added unit checks in `tests/HelperSafetyTests.swift`.
2. **Rust host (`crates/goat2-host-cua/`)**:
   - Extended `HelperHello` (`driver.rs`, `helper/probe.rs`, `driver/start.rs`) with optional `accessibility` and `screen_recording` booleans.
   - Added `reconcile_helper_grants` in `status.rs` (called from `finalize_probe_status_in` on macOS only). Reconciliation only applies when `HELPER_BUNDLE_IDS` contains `helper.bundle_id` and `status.source` proves the driver ran embedded under that exact helper (`embedded == true`, `attribution == "host"`, `responsible_pid == helper.pid`, `responsible_pid != pid`, and `responsible_bundle_id` agrees when present). Host attribution (`PermissionStatus::host_attributed`) remains enforced independently before any grant counts.
   - Added secret-free `tracing::debug!` / `tracing::info!` comparing helper preflight vs driver `check_permissions`.
   - Added RED→GREEN regression test (`helper_hello_screen_recording_grant_reconciles_driver_false_negative`) plus revocation, unattributed-driver, terminal-host, and legacy-helper tests in `status/tests.rs` and `driver/tests.rs`.
3. **Desktop TS (`apps/desktop/src/cua/`)**:
   - Extended `HelperHelloMessage` and `parseHelperHello` (`helperReadiness.ts` + `helperReadiness.test.ts`) to parse optional `accessibility`, `screenRecording`, and `inputMonitoring` booleans.

## Verification

- RED before fix: `cargo test -p goat2-host-cua --lib helper_hello_screen_recording_grant_reconciles_driver_false_negative` failed with `left: PermissionMissing, right: Ready` (`screen_recording: Missing`).
- GREEN after fix:
  - `cargo test -p goat2-host-cua --lib -- cua::status::tests cua::permissions::tests cua::driver::tests::a_helper_hello` — 74 passed, 0 failed (1 ignored: real driver).
  - `cargo clippy -p goat2-host-cua --lib --tests -- -D warnings` — 0 warnings.
  - `scripts/test-computer-use-helper.sh` — all 9 Swift test suites passed (`HelperSafetyTests.swift`: 141 checks).
  - `xcrun swiftc -typecheck apps/desktop/native/computer-use-helper/*.swift` — exit 0.
  - `node --test apps/desktop/src/cua/helperReadiness.test.ts` — 5 passed, 0 failed.
  - `node scripts/check-ratchets.ts` — PASS (`crates/goat2-host-core/src/` net delta: 0).
  - `pnpm --filter @goat2/desktop typecheck` — exit 0.
- `NOT RUN:` Signed Nightly `.app` live E2E on macOS 26 with TCC System Settings toggle (requires signed Nightly build + interactive macOS Privacy & Security toggle).
