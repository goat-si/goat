# Server Archive Wave 0 P0 Fixes (Option A)

## Goal
Land Option A (`core_plus_verified_capabilities`) Wave 0 with zero release-contract breakage:
1. **P0-1**: Unblock packaged macOS server archives (`runtime-manifest.json`, no bundled `cua-driver`) from dead-ending in `PackagedDriverUnavailable` so verified SHA-256 cache and opt-in `GOAT2_CUA_AUTO_INSTALL=1` work while preserving fail-closed checks.
2. **P0-2**: Auto-discover bundled `speech-helper/dist/main.js` (and `<data_dir>/tools/speech-helper/dist/main.js` capability pack fallback) with bundled `node` on headless server archives while preserving explicit `GOAT2_SPEECH_HELPER_*` overrides and packaged regular non-symlink verification.
3. **P0-3**: Pass `--features goat2-host/semantic-onnx-dynamic` in `scripts/build-goat2-server-archive.sh` to match `.github/workflows/goat2-release.yml` and preserve Linux glibc 2.28 safety.
4. **P1-1a**: Share `<data_dir>/tools/chrome-headless-shell/` verified cache with `@goat2/browser-helper` and `goat2-host-screen` (regular non-symlink executable check, no symlink escape) and replace blind `npx` install hints on server-only hosts.
5. **P1-4a**: Detect `herdr-core` (`hc`) `hello` `version` drift against `HC_PINNED_VERSION` (`0.1.22`), emit structured warnings, and surface daemon diagnostics without killing live user PTY sessions.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` @ `0bcc5bdc38e` (2026-12-07).
- Observed / inferred from source before edits:
  - `crates/goat2-host-cua/src/cua/provision.rs:1852` returned `true` for `TargetPlatform::DarwinUniversal`, causing packaged macOS server archives to fail closed with `PackagedDriverUnavailable` instead of falling through to verified cache / `GOAT2_CUA_AUTO_INSTALL=1`.
  - `crates/goat2-host-speech/src/speech/mod.rs:258-285` only checked `GOAT2_SPEECH_HELPER_ENTRY`, leaving bundled `speech-helper/` unwired on headless server archives.
  - `scripts/build-goat2-server-archive.sh:49` omitted `--features goat2-host/semantic-onnx-dynamic`.
  - `apps/browser-helper/src/browserDiscovery.ts` and `crates/goat2-host-screen/src/screen/browser_helper.rs` never checked `<data_dir>/tools/chrome-headless-shell/` and suggested `npx playwright install chromium` even when `npx` was unavailable.
  - `crates/goat2-host-terminal/src/terminal/client.rs:331-339` and `service.rs:646-662` ignored `hello` `version` vs `HC_PINNED_VERSION`.

## Decisions
- **P0-1**: Align `platform_bundles_driver_in_package` strictly with `CUA_DRIVER_BUNDLE_PLATFORMS = ["windows"]` (`WindowsX86_64 | WindowsArm64`). Packaged macOS/Linux hosts still verify fail-closed if a bundled `cua-driver` entry is present beside `host_exe`, and never consult unverified `GOAT2_CUA_DRIVER` / `PATH`.
- **P0-2**: Mirror `engine-helper`/`forge-helper`/`browser-helper` discovery inside `crates/goat2-host-speech/src/speech/mod.rs` (`resolve_speech_helper_from`), enforcing regular non-symlink relative paths for auto-discovered entries and bundled Node binaries, and fail-closed on packaged hosts when bundled symlinks are detected or no verified Node exists.
- **P1-1a**: Forward `<data_dir>/tools/chrome-headless-shell` explicitly via `GOAT2_CHROME_HEADLESS_SHELL_DIR` and `initialize.chromeHeadlessShellDir` (without leaking the whole `GOAT2_DATA_DIR`), and mirror the verified-cache check inside `BrowserHelperConfig::has_browser_binary` so readiness probes succeed before spawning Node.
- **P1-4a**: Preserve all live PTY sessions across `hc` upgrades (never kill a shared `herdr-core` daemon that may host user or v1 terminals). Log a structured `tracing::warn!` on handshake drift and expose `HcClient::server_version()`, `HcClient::version_status()`, and `TerminalService::daemon_diagnostics()`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_server_archive_wave0_p0` | Wave 0 lane | Option A Wave 0 (P0-1, P0-2, P0-3, P1-1a, P1-4a) | pending commit on top of `0bcc5bdc38e` (2026-12-07) |

## Verification Proofs
All commands observed on working tree (prior to final commit):
- Red-first regressions observed failing before fixes:
  - P0-1: `cargo test -p goat2-host-cua --locked -- packaged_macos_server_archive_without_bundled_driver resolve_direct_driver_wires_provision_driver` -> FAILED with `PackagedDriverUnavailable` before fix; PASSED (3/3 including Linux matrix) after fix.
  - P0-2: `cargo test -p goat2-host-speech --locked -- speech_service_auto_discovers_tools_speech_helper_when_env_unset` -> FAILED before fix; PASSED (2/2 including bundled server archive + env override + symlink guards) after fix.
  - P0-3: `node --test scripts/release/server-archive-layout.test.ts` -> FAILED (`1 fail / 3 pass`) before fix; PASSED (`4 pass / 0 fail`) + `bash -n scripts/build-goat2-server-archive.sh` after fix.
  - P1-1a: `pnpm --filter @goat2/browser-helper exec vitest run test/browserDiscovery.test.ts` -> FAILED (`2 fail / 7 pass`) before fix; PASSED (`9 pass / 0 fail`) after fix.
- Final verification gates (observed green):
  - `cargo fmt --all -- --check` -> exit 0
  - `cargo test -p goat2-host-cua -p goat2-host-speech -p goat2-host-terminal -p goat2-host-screen --locked` -> exit 0 (`goat2-host-cua`: 598 passed, 0 failed, 7 ignored; `goat2-host-screen`: 249 passed + 1 doctest, 0 failed; `goat2-host-speech`: 40 passed, 0 failed; `goat2-host-terminal`: 56 passed, 0 failed, 1 ignored)
  - `cargo clippy -p goat2-host-cua -p goat2-host-speech -p goat2-host-terminal -p goat2-host-screen -p goat2-host --all-targets --locked -- -D warnings` -> exit 0
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
  - `pnpm --filter @goat2/browser-helper typecheck && pnpm --filter @goat2/browser-helper test` -> exit 0 (20/20 files, 120/120 tests)
  - `node --test scripts/release/server-archive-layout.test.ts` -> exit 0 (4/4 tests)
  - `pnpm check:ratchets` -> exit 0 (0 regressions)
  - `node scripts/check-discipline.ts` -> exit 0 (0 findings)
- `NOT RUN:` full Linux server archive build (`scripts/build-goat2-server-archive.sh` is Linux-only), Windows build/tests, full workspace `cargo test --workspace`.

## Open Gaps
- Option A Wave 1 capability packs and server archive slimming remain deferred to subsequent waves as scoped.
