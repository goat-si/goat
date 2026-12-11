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
| `feat/chrome-mv3-extension-e2-e3` | PR 1 (`E2`): Native Messaging shim, OS IPC, framing/chunking, mutual HMAC, multi-profile broker, 3-OS installer | In progress (2026-12-11) |

## Verification Proofs
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen chrome_bridge` -> 16 passed, 0 failed (observed now, including R1 regressions).
- `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host --test chrome_bridge_shim` -> 3 passed, 0 failed (observed now).
- `CARGO_BUILD_JOBS=3 cargo clippy -p goat2-host-screen --tests -- -D warnings` -> 0 warnings (observed now).
- `cargo fmt --check` -> clean (observed now).
- `python3 scripts/check-layers.py --manifests` -> 54 crates, 0 violations (observed now).
- `pnpm check:ratchets` -> all 37 ratchets & unwired seams pass (observed now).
- `NOT RUN:` Windows Named Pipe live runtime test (macOS host; Windows compilation/API paths audited statically and covered by CI).

## Open Gaps
- `E3` (`apps/chrome-extension/`), `E1` (`CdpTransport` + `TabLifecycleAdapter` + `@goat2/browser-core`), and `E4` (`BrowserEngine::Chrome` routing + real Chromium `--load-extension` E2E + CWS packet) follow as PRs 2–4.
