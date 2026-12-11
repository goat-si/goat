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
| `feat/chrome-mv3-extension-e3` | PR 2 (`E3`): `apps/chrome-extension/` 6-permission MV3 extension | PR #5274 open, Fast CI pending (2026-12-11) |
| `feat/chrome-mv3-extension-e1` | PR 3 (`E1`): `CdpTransport`, `TabLifecycleAdapter`, COOP `Reattaching`, fixed 8-char AX password masking, `@goat2/browser-core` | Local verification complete, entering Neon review (2026-12-11) |

## Verification Proofs
- **E2 (#5271)**: `cargo test -p goat2-host-screen chrome_bridge` (16/16), `cargo test -p goat2-host --test chrome_bridge_shim` (3/3), `clippy -D warnings`, `check-layers`, `pnpm check:ratchets`, Neon R1/R2 PASS, Fast CI 25/25 PASS -> squashed onto `goat2` (`21305c8969c`).
- **E1 (`feat/chrome-mv3-extension-e1`)**:
  - `CARGO_BUILD_JOBS=3 cargo clippy -p goat2-host-screen --tests -- -D warnings` -> 0 warnings (observed now).
  - `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=4 cargo test -p goat2-host-screen direct_cdp -- --skip live_chromium` + solo `pdf_text::bounds_tests` -> 149/149 passed (observed now).
  - `pnpm --filter @goat2/browser-core typecheck && test && check:parity` -> 4/4 passed, 14/14 scripts byte-identical (observed now).
  - `pnpm --filter @goat2/desktop typecheck` + automation unit tests -> 14/14 passed (observed now).
  - `pnpm -r typecheck` -> all 17 workspace packages passed (observed now).
  - `pnpm check:ratchets` & `python3 scripts/check-layers.py --manifests` -> 0 violations (observed now).
- `NOT RUN:` Windows Named Pipe live runtime test (macOS host; Windows compilation covered by CI). Live Chromium `--load-extension` E2E (scoped to PR E4).

## Open Gaps
- PR #5274 (`E3`) awaiting Fast CI merge; PR 3 (`E1`) entering Neon review; PR 4 (`E4`: `BrowserEngine::Chrome` routing, real Chromium `--load-extension` E2E 5-suite gate, CWS packaging & review packet) follows once E1 + E3 land.
