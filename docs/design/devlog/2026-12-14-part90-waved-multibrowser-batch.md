# Part 90 Wave D: Multi-Browser Extension Packaging (Chrome + Firefox 128+ + Safari), DNS-Rebinding/Private-IP Defense, `1..=25` Browser Batch & 14,000-Char Compressed Snapshot

## Goal
Close the two remaining Browser Use PRD Part 90 Wave C/D gaps cleanly on `goat2`:
1. **Multi-Browser Extension (`apps/chrome-extension/`)**:
   - Single-source, zero-duplicate-logic 3-target manifest generation and deterministic packaging for **Chromium (MV3)**, **Firefox 128+ (MV3 with `browser_specific_settings.gecko`, `background.scripts`, and Firefox-safe permissions)**, and **Safari Web Extension**.
   - Extension-side `webRequest` / `webNavigation` / `tabs.onUpdated` / CDP `Network.*` DNS-rebinding & private-IP blocklist defense matching GOAT 2's host-side blocked-host policy (fail-closed for loopback, RFC 1918, CGNAT, ULA, IPv4-mapped/translated IPv6, NAT64, 6to4, Teredo, and non-allowlistable cloud metadata/link-local targets unless explicitly user-allowlisted).
2. **`1..=25` Atomic Browser Action Batch & `<= 14,000`-Char Compressed Snapshot (`crates/goat2-host-screen/src/screen/tabs/` & `crates/goat2-screen-cell/`)**:
   - Bounded `1..=25` atomic browser action batching (`tab_batch` / `tab.batch(steps, opts?)`) with closed 17-method allowlist, atomic preflight, stop-on-refusal, accurate `Effect` (`not_sent` / `started` / `unknown`) accounting, zero retry after `Started`/`Unknown`, snapshot staleness enforcement across in-batch `observe`, and `cell_halted_by` propagation on `Unknown` (`possibleCommit: true`).
   - Deterministic `<= 14,000`-character compressed accessibility/DOM snapshot truncation (`COMPRESSED_SNAPSHOT_MAX_CHARS = 14_000`) with `truncated`, `totalChars`, and `omittedNodes` metadata.

## Baseline & Audit Evidence
- **Base commit**: `2a3a8a6916` (`origin/goat2`, 2026-12-14).
- **Observed pre-implementation gaps (inferred from reading code at `2a3a8a6916`)**:
  - `apps/chrome-extension/manifest.json` and `scripts/package-cws.mjs` only targeted Chrome MV3 (`chrome.*` assumed directly; `debugger`, `tabGroups`, `downloads`, `chrome.storage.session`, `chrome.runtime.onUpdateAvailable` accessed unconditionally).
  - `apps/chrome-extension/src/urlGuard.ts` lacked raw-authority pre-validation (`@`, `\`, `%`, non-decimal IPv4), 128-bit IPv6 canonicalization/tunnel decoding (NAT64, 6to4, Teredo, IPv4-mapped/compatible/translated), private/metadata fail-closed enforcement, explicit user allowlist (`allowlistedPrivateHosts`), and runtime DNS-rebinding interception/quarantine (`webRequest` / `webNavigation` / CDP `Network.*`).
  - `crates/goat2-host-screen/src/screen/tabs/` had no `TabMethod::Batch` (`tab_batch`) and `observe_budget.rs` budgeted by bytes only without a 14,000-char compressed snapshot cap or `totalChars` / `omittedNodes` fields.
- **Dual A-Gate Plan Audit (2 independent `antigravity / gemini-4-neon` reviewers)**:
  - **Reviewer 1 (Extension Security & Packaging)**: verdict `REVISE` (4 P0, 7 P1, 5 P2). All P0/P1 findings folded into implementation:
    - Raw-authority pre-check before `new URL()` (reject `@`, `\`, whitespace/control, `%`, empty/leading/trailing labels, octal/hex/short/single-int IPv4).
    - Strict 128-bit IPv6 parser/classifier covering NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), 6to4 (`2002::/16`), Teredo (`2001:0000::/32`), IPv4-mapped/compatible/translated, and permanently-blocked non-allowlistable metadata/link-local (`169.254.0.0/16`, `100.100.100.200`, `fe80::/10`, `fd00:ec2::254`, metadata hostnames).
    - Extension-side `webRequest` uses `["http://*/*", "https://*/*"]` (never `<all_urls>`), matches allowlist only on request hostname (never resolved IP), allows public-to-public CDN rotation, ignores untracked tabs and empty cached IPs, and caps quarantine map at `1024` entries.
    - Zero-buffer `Network.enable` (`maxTotalBufferSize: 0`, `maxResourceBufferSize: 0`) with `hostEnabledNetwork` suppression so unsubscribed `Network.*` CDP events do not flood Native Messaging.
    - `sync_blocked_hosts` preserves existing `allowlistedPrivateHosts` when omitted; `allowlistedPrivateHosts` and `quarantinedHosts` persist across service-worker/background restarts in `storage.session`.
    - Cross-browser runtime adapter (`browserTargets.ts`, `browserRuntime.ts`), Safari-safe permissions (no `webRequest`, no `incognito`, optional `notifications`), Firefox 128+ (`browser_specific_settings.gecko`, `background.scripts`, Firefox-safe permissions), shared deterministic zip utility (`scripts/zip-utils.mjs`).
  - **Reviewer 2 (Rust `tab_batch` & `<= 14,000`-char Snapshot)**: verdict `REVISE` (5 P0, 5 P1, 3 P2). All P0/P1 findings folded into implementation:
    - Closed 17-method allowlist (blocks `stopOnFailure: false`, secrets, evaluate, upload, close, storage, routes, nested batch, `observe({ screenshot/annotate: true })`, clipboard paste chords via shared `classify_tab_press_key_clipboard_chord`, blocked/invalid URLs; allows leaving Tier A via `[navigate_tab(safe), observe]`).
    - Exact `BatchEffect::{NotSent, Started, Unknown}` accounting: clean/scrolled refusals return halted result without tripping `cell_halted_by`; `Unknown` returns error with `possibleCommit: true` and strictly PII-free `batchSummary` to trip `cell_halted_by`.
    - `call_budget.admit_n(steps.len() - 1)` charged after halt/estop checks; `DeliveryGuard` supports multiple origins (`Vec<String>`) with deterministic site-note rollback on step compaction.
    - Snapshot staleness guard across all ref slots, including post-in-batch `observe` `observationId` verification.
    - Single-pass `truncate_str_to_json_bytes_and_chars` enforcing `COMPRESSED_SNAPSHOT_MAX_CHARS = 14_000`, `OMITTED_META_HEADROOM_BYTES = 16`, `totalChars`, and `omittedNodes`, plus `diff -> full` char-cap fallback.
    - `prelude.js` pre-resolves `RefHandle`/`ElementHandle` arguments before `__checkArgs` and syncs post-batch observation/site-note state.

## Decisions
1. **Single-source erasable TypeScript target manifest builder (`apps/chrome-extension/src/browserTargets.ts`)**: Node 22 runs `scripts/package-extension.mjs` and `scripts/lint-bundle.mjs` importing `browserTargets.ts` directly with zero duplication across Chromium, Firefox 128+, and Safari.
2. **Minimal contract & dispatch glue outside `tabs/`**: Kept outside-`tabs/` edits to exact compilation/contract requirements (`crates/goat2-host-screen/src/screen/tabs.rs`, `child/tab_call.rs`, `child/write_task.rs`, `supervisor.rs`, `app_port/tests.rs`, `packages/contracts/src/screenCode.ts`) because `leapfrog_tests.rs` enforces `TabMethod::route` <-> `packages/contracts/src/screenCode.ts` (`ScreenMethod`) parity and `app_port/tests.rs` enforces `__screen` <-> `prelude.js` parity. Zero lines touched in forbidden paths (`crates/goat2-host-core/src/`, `crates/goat2-host-cua/`, `apps/mobile/`, `apps/web/src/shell/`, `apps/web/src/settings/`).
3. **Host-side `allowlistedPrivateHosts` forwarding (follow-up)**: The extension now accepts `allowlistedPrivateHosts` both on `sync_blocked_hosts` and via `sync_allowlisted_hosts`. Because `crates/goat2-host-core/src/` is explicitly out of scope for this lane, wiring host-config persistence/UI for `allowlistedPrivateHosts` into the native-messaging sync payload remains a clean follow-up once host-core is touched.
4. **Dual C-Gate Code Review (pending / updated below)**: 2 independent `antigravity / gemini-4-neon` reviewers inspect the committed diff before PR creation.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/17c1904c` | Part90-WaveD (Neon) | Multi-browser extension packaging + DNS-rebinding/private-IP guard + `1..=25` browser batch + 14k compressed snapshot | pending commit on `2a3a8a6916` (2026-12-14) |

## Verification Proofs
Pre-commit working-tree verification on `2a3a8a6916` + local changes (observed now; will be re-run after C-Gate fixes on final head):
- `pnpm --filter @goat2/chrome-extension typecheck` -> exit 0
- `pnpm --filter @goat2/chrome-extension test` -> exit 0 (10 test files, 78 passed, 0 failed)
- `pnpm --filter @goat2/chrome-extension build && pnpm --filter @goat2/chrome-extension lint:bundle && pnpm --filter @goat2/chrome-extension package:cws && pnpm --filter @goat2/chrome-extension package:all` -> exit 0; deterministic packages:
  - `chromium.zip` (matches `package:cws` byte-for-byte): `370b480cd17d7110329b0351a7733355522700d025793b97647f3b7c3fff9c01`
  - `firefox.xpi`: `63f3741fb5abfb520f5ca89e4f7590a45b272d277632584b0157351e0b234e00`
  - `safari.zip`: `4e88e8ec57fadeccca135a690dd66c05005dfd677141e850d970ad4eca47c850`
- `cargo fmt --all -- --check` -> exit 0
- `cargo clippy -p goat2-host-screen -p goat2-screen-cell --all-targets -- -D warnings` -> exit 0 (0 warnings)
- `cargo test -p goat2-host-screen --lib` -> exit 0 (715 passed, 0 failed)
- `cargo test -p goat2-screen-cell` -> exit 0 (126 passed: 42 + 29 + 1 + 54, 0 failed)
- `pnpm -r typecheck` -> exit 0 (22 packages)
- `pnpm lint:oxlint` -> exit 0 (0 errors, 0 warnings)
- `pnpm check:ratchets` -> exit 0 (all ratchets pass)
- `python3 scripts/check-layers.py --manifests` -> exit 0 (65 crates, 0 violations)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`

`NOT RUN:`
- `apps/chrome-extension/e2e/run-e2e.ts` against live Chromium/Firefox/Safari browser binaries (unit + contract + bundle-lint + deterministic packaging verified; browser-binary E2E and manual Firefox/Safari Xcode converter install require interactive browser runtimes).
- `ci:*` opt-in GitHub Actions labels (`ci:rust-test`, `ci:rust-full`, `ci:web`): explicitly omitted per lane directive (`0 ci:* labels`, `merge=false`; Fast CI watched to green).

## Open Gaps
1. Host-core persistence & settings UI wiring for forwarding user-configured `allowlistedPrivateHosts` over native messaging (`crates/goat2-host-core/src/` was out of scope for this lane).
2. Live browser-binary E2E verification on Firefox 128+ (`web-ext`) and Safari Web Extension (`xcrun safari-web-extension-converter`).
