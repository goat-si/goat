# Chrome MV3 Extension Bridge (`E1`–`E4`)

## Goal
Connect an external, already-logged-in Chrome/Chromium browser to `goat2-host` via a thin Manifest V3 extension (`apps/chrome-extension/`) sharing the trusted Rust `direct_cdp` core and `@goat2/browser-core`, with zero listening TCP ports, OS-hardened local IPC, mutual HMAC-SHA256 authentication, 6-permission minimal manifest, explicit human control (`user_in_control` / `mustLookAgain`), and `BrowserEngine::Chrome` routing.

## Baseline & Audit Evidence
- Baseline: `origin/goat2 @ f06fd3072ba` (2026-12-11).
- Strategic non-conflicting PR order: `E2` (new `chrome_bridge` module + shim + 3-OS CLI) -> `E3` (new `apps/chrome-extension/` package) -> `E1` (extract `CdpTransport` + `TabLifecycleAdapter` + `@goat2/browser-core` on fresh `origin/goat2`) -> `E4` (`BrowserEngine::Chrome` routing, real Chromium `--load-extension` E2E, CWS packaging).

## Decisions
- **Native Messaging + OS-hardened local IPC (zero TCP ports)**: `goat2-host --chrome-native-host` runs a `<10 ms` stdio shim connecting to `<data_dir>/run/chrome-bridge.sock` (`0700`/`0600` non-symlink + `peer_cred()` UID match on Unix) or `\\.\pipe\goat2-chrome-bridge-<hash>` (user-SID SDDL DACL + `PIPE_REJECT_REMOTE_CLIENTS` + `EqualSid` on Windows).
- **Symmetric 768 KiB chunking + duplicate-key JSON rejection**: Outbound Host -> Extension frames stay `<= 900,000 B` (below Chrome's 1 MiB Native Messaging cap). Pre-auth frames (`<= 16 KiB`) are scanned for duplicate JSON object keys (including Unicode escapes) before `serde_json` parsing.
- **Two-tier local authentication**: Per-host-start 256-bit `bridgeSecret` (`0600` `run/chrome-bridge.token`) authenticates the local shim preamble over OS-verified IPC; per-profile persistent 256-bit `pairKey` (`0600` `chrome-bridge/pairs.json`) drives the 4-step mutual HMAC-SHA256 handshake (`hello` -> `auth.challenge` -> `auth.response` -> `auth.ok`, `10 s` TTL, `30 s` clock skew, `replaced_by_newer_connection` superseding).
- **3-OS Native Messaging installer (`goat2-host chrome-bridge install|uninstall|status|doctor`)**: Supports 10 macOS browsers, 9 Linux browsers (with Flatpak/Snap portal diagnostics), and 4 Windows `HKCU` registry browsers via Win32 `windows-sys` (`reg.exe` never invoked). Chrome `Preferences` and `Local State` are never modified.

## Active Branches/SHAs
| Branch | Scope | Status / SHA (date) |
|---|---|---|
| `feat/chrome-mv3-extension-e2-e3` | PR 1 (`E2`): Native Messaging shim, OS IPC, framing/chunking, mutual HMAC, multi-profile broker, 3-OS installer | Merged as #5271 (`21305c8969c`, 2026-12-11) |
| `feat/chrome-mv3-extension-e3` | PR 2 (`E3`): `apps/chrome-extension/` 6-permission MV3 extension | Merged as #5274 (`5a4d86ab4da`, 2026-12-11) |
| `feat/chrome-mv3-extension-e1` | PR 3 (`E1`): `CdpTransport`, `TabLifecycleAdapter`, COOP `Reattaching`, fixed 8-char AX password masking, `@goat2/browser-core` | Merged as #5280 (`0a3179bf651`, 2026-12-11) |
| `feat/chrome-mv3-extension-e4` | PR 4 (`E4`): `BrowserEngine::Chrome` routing, `ChromeExtensionEngine`, `screen.claimTab`, official icons/store assets, deterministic `package:cws`, CWS review packet, real Chromium `--load-extension` E2E 5-suite gate | Verification complete, entering review (2026-12-11) |

## Verification Proofs
- **E2 (#5271)**: `cargo test -p goat2-host-screen chrome_bridge` (16/16), `cargo test -p goat2-host --test chrome_bridge_shim` (3/3), `clippy -D warnings`, `check-layers`, `pnpm check:ratchets`, independent review R1/R2 PASS, Fast CI 25/25 PASS -> squashed onto `goat2` (`21305c8969c`).
- **E3 (#5274)**: `pnpm --filter @goat2/chrome-extension typecheck && test && build && lint:bundle` (43/43 Vitest), `pnpm -r typecheck`, `pnpm check:ratchets`, independent review R1/R2 PASS, Fast CI 26/26 PASS -> squashed onto `goat2` (`5a4d86ab4da`).
- **E1 (#5280)**: `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`, `direct_cdp` 139/139, `@goat2/browser-core` 4/4 + 14/14 script byte parity, `@goat2/desktop` automation 14/14, `pnpm check:ratchets`, independent review R1/R2 resolved, Fast CI 26/26 PASS -> squashed onto `goat2` (`0a3179bf651`).
- **E4 (`feat/chrome-mv3-extension-e4`)**:
  - `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` (6/6) + `cargo test -p goat2-contracts` (123 unit + all integration/doc tests PASS).
  - `CARGO_BUILD_JOBS=3 cargo clippy -p goat2-screen-cell -p goat2-host-screen -p goat2-host-mcp-catalog -p goat2-host-skills -p goat2-host-core -p goat2-host --all-targets -- -D warnings` (0 warnings).
  - `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen engines` + `cargo test -p goat2-screen-cell --lib` + `cargo test -p goat2-host-skills`.
  - `pnpm --filter @goat2/chrome-extension typecheck && test && build && lint:bundle` (43/43 Vitest, brand PNG IHDR dimensions `16/32/48/128`, 0 `.svg`/`.map`/`store-assets` in `dist/`).
  - `pnpm --filter @goat2/chrome-extension package:cws`: deterministic ZIP (`13` files, `41,678` bytes, reproducible SHA-256 `322513ff0f731347012f1ebd9f9bd268245fd861f40def970fbb87a35c0911dc`).
  - `pnpm --filter @goat2/chrome-extension test:e2e`: 5/5 real Chromium `--load-extension=dist` suites PASS (HMAC auth + GOAT group + redacted screenshot + 0 orphan groups; in-place user claim + `stale_tab_mention` + blind-fill; depth-2 nested OOPIF + closed Shadow DOM + COOP `surfaceGeneration` survival; overlay Take over / popup Hand back / `stale_generation` / `canceled_by_user`; security negatives + `2.62 MiB` chunked PNG transfer).
  - `pnpm -r typecheck` (all 18 workspace packages PASS), `pnpm check:ratchets` (0 regressions; `host-core-src-lines` 119672/119680, `prompt-budget` 15109/15206), `python3 scripts/check-layers.py --manifests` (54 crates, 0 violations).
- `NOT RUN:` Windows Named Pipe live runtime test on macOS host (Windows cross-compilation covered by CI `Fast Windows Rust check`).

## Open Gaps
- None after E4 merges; follow-on Chrome Web Store Unlisted submission uses `docs/chrome-extension/CWS_REVIEW_PACKET.md`, `apps/chrome-extension/store-assets/`, and `pnpm --filter @goat2/chrome-extension package:cws`.
