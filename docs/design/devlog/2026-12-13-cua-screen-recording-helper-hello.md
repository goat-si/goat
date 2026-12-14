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

## 2026-12-14 follow-up on #5637

Devin reported that Nightly `b3d33bb14542`, which contains #5843, still showed
`permission_missing` after a full relaunch on macOS 26.6.2. The earlier diagnosis
did not account for a negative helper preflight. The report includes neither the raw
helper hello nor a capture attempt, so the reason for that Mac's negative result
remains unconfirmed.

### Audit against goat2 at ad596c798b6e

- `crates/goat2-host-cua/src/cua/status.rs:738` starts the driver. Its packaged
  path in `driver/stdio_start.rs:27` uses the verified helper with `--mcp`.
  The launcher checks its parent, then re-execs the disclaimed service
  (`apps/desktop/native/computer-use-helper/main.swift:269`).
  `McpRelay.swift:77` read Screen Recording once before AppKit registration.
  The service greeting at `main.swift:1126` also preceded registration.
  Only the explicit permissions RPC allowed a settling interval.
- A driver attributed to Electron, the Rust host, itself, or another helper
  would produce `identity_unverified` at `crates/goat2-host-cua/src/cua/status/answer.rs:112`.
  The reported state got past this check. The parser accepts an omitted responsible
  bundle only with the exact helper PID and the embedded host attribution.
- `crates/goat2-host-cua/src/cua/desktop_apps/live.rs:459` read both grants
  and window names in the host. A separate helper grant could never supply titles.
- Compared GOAT 1 `origin/dev` at `bd37d35b33`, helper `main.swift:453` and
  `Frames.swift:126`. Retained GOAT 2's existing public preflight and live
  capture guards. No v1 code copied.

### Changes and proof on goat/8af2183e at dc7f139ba4

The disclaimed service initializes AppKit before the greeting. The MCP greeting
and picker retry a negative Screen Recording preflight silently for up to two
seconds. A persistent false stays false. Window metadata never implies permission.
The host uses the same source predicate for reconciliation and readiness, rejecting
zero and out-of-range PIDs. Logs limit bundle names to known GOAT identities,
classify other values, and omit raw source data and titles.

For the enabled packaged picker, `desktop_apps/helper_windows.rs:64` verifies the
responsible GOAT app and channel. `helper/service_client.rs:469` opens a fresh
service for one feature-gated request. Its bounded answer carries both helper
grants and on-screen window rows. A missing or malformed reply yields no titles.
The host merges by PID and retains exclusions, deduplication and label limits.

- RED with the single-read Swift implementation, a grant arriving at 300 ms
  was missed. Before the Rust changes, the two `packaged_nightly_` cases failed
  on the host-only snapshot and an invalid driver PID accepted as ready.
- GREEN `cargo test --locked -p goat2-host-cua` passed 979 with 7 ignored and
  no failures. Includes the fresh service pipe, rejected bundle, actual returned
  title, malformed reply and denied grant cases.
- The two pure Swift suites `GrantSettleTests` and `HelperSafetyTests` passed
  159 checks including the worst-case escaped reply. From the helper directory,
  `xcrun swiftc -O -target arm64-apple-macos13.0 -lbsm -o <scratch-output> *.swift`
  linked successfully.
- #5963 removed the private SPI ratchet from the base. Running its analyzer
  from `5989d1d01f` over the 11 changed production inputs found zero violations.
- NOT RUN: Live signed Nightly macOS 26.6.2 grant, relaunch, capture and revocation.
  The task excluded live data. A packaged retest should compare the new
  preflight log fields with Settings and the picker before and after revocation.

### Review follow-up at 96275a8508

Astra found no blocking issues on `dc7f139ba4`. Its two P2s concerned an
unavailable helper being treated as a denial and a disabled packaged host
falling back to host titles. The disabled picker regression failed before this
follow-up. The packaged provider now returns inventory alone when disabled or
unavailable, and distinguishes `helper_unavailable` from `permissions_needed`.
The latter requires a well-formed permission reply.

- `cargo test --locked -p goat2-host-cua` passed 980 with 7 ignored and zero failures.
- `cargo clippy --locked --all-targets -p goat2-host-cua -- -D warnings`,
  `cargo fmt --check` and `node scripts/check-discipline.ts` exited 0.
- `cargo check --locked -p goat2-host-core` and
  `cargo test --locked -p goat2-host --lib unified_skills_and_zero_prompt_desktop_apps_over_ws`
  passed on `dc7f139ba4`. The WebSocket test uses an injected desktop provider.
- Repeated the WebSocket test on `96275a8508` with 1 pass and 0 failures.
  `pnpm run check:ratchets` passed. The historical private SPI scan again
  reported 0 findings on the same 11 production files.
