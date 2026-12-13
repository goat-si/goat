# Part 90 Wave D: Multi-Browser Extension Packaging (Chrome + Firefox 128+ + Safari), DNS-Rebinding/Private-IP Defense, `1..=25` Browser Batch & 14,000-Char Compressed Snapshot

## Goal
Close the two remaining Browser Use PRD Part 90 Wave C/D gaps cleanly on `goat2`:
1. **Multi-Browser Extension (`apps/chrome-extension/`)**:
   - Single-source, zero-duplicate-logic 3-target manifest generation and deterministic packaging for **Chromium (MV3)**, **Firefox 128+ (MV3 with `browser_specific_settings.gecko`, `background.scripts`, and Firefox-safe permissions)**, and **Safari Web Extension**.
   - Extension-side `webRequest` / `webNavigation` / `tabs.onUpdated` / CDP `Network.*` DNS-rebinding & private-IP blocklist defense matching GOAT 2's host-side blocked-host policy (fail-closed for loopback, RFC 1918, CGNAT, ULA, deprecated site-local `fec0::/10`, IPv4-mapped/compatible/translated IPv6, NAT64, 6to4, Teredo, and permanently non-allowlistable cloud metadata/link-local targets unless explicitly user-allowlisted).
2. **`1..=25` Atomic Browser Action Batch & `<= 14,000`-Char Compressed Snapshot (`crates/goat2-host-screen/src/screen/tabs/` & `crates/goat2-screen-cell/`)**:
   - Bounded `1..=25` atomic browser action batching (`tab_batch` / `tab.batch(steps, opts?)`) with closed 17-method allowlist, atomic preflight, stop-on-refusal, accurate `BatchEffect` (`not_sent` / `started` / `unknown`) accounting, zero retry after `Started`/`Unknown`, snapshot staleness enforcement across in-batch `observe`, RAII site-note rollback, hard `return_bytes` backstop, and `cell_halted_by` propagation on `Unknown` (`possibleCommit: true`).
   - Deterministic `<= 14,000`-character compressed accessibility/DOM snapshot truncation (`COMPRESSED_SNAPSHOT_MAX_CHARS = 14_000`) with `truncated`, `totalChars`, and `omittedNodes` metadata.

## Baseline & Audit Evidence
- **Base commit**: `2a3a8a6916d74f270fe4361b61cb0fb37c86c130` (`origin/goat2`, 2026-12-14).
- **Observed pre-implementation gaps (inferred from reading code at `2a3a8a6916`)**:
  - `apps/chrome-extension/manifest.json` and `scripts/package-cws.mjs` only targeted Chrome MV3 (`chrome.*` assumed directly; `debugger`, `tabGroups`, `downloads`, `chrome.storage.session`, `chrome.runtime.onUpdateAvailable` accessed unconditionally).
  - `apps/chrome-extension/src/urlGuard.ts` lacked raw-authority pre-validation (`@`, `\`, `%`, control chars, non-`://` delimiters, non-decimal/IDNA IPv4), 128-bit IPv6 canonicalization/tunnel decoding (NAT64, 6to4, Teredo, IPv4-mapped/compatible/translated), private/metadata fail-closed enforcement, explicit user allowlist (`allowlistedPrivateHosts`), and runtime DNS-rebinding interception/quarantine (`webRequest` / `webNavigation` / CDP `Network.*`).
  - `crates/goat2-host-screen/src/screen/tabs/` had no `TabMethod::Batch` (`tab_batch`) and `observe_budget.rs` budgeted by bytes only without a 14,000-char compressed snapshot cap or `totalChars` / `omittedNodes` fields.
- **Dual A-Gate Plan Audit (2 independent `antigravity / gemini-4-neon` reviewers)**:
  - **Reviewer 1 (Extension Security & Packaging)**: `REVISE` (4 P0, 7 P1, 5 P2) — all P0/P1 folded into implementation.
  - **Reviewer 2 (Rust `tab_batch` & `<= 14,000`-char Snapshot)**: `REVISE` (5 P0, 5 P1, 3 P2) — all P0/P1 folded into implementation.
- **Dual C-Gate Code Review (2 independent `antigravity / gemini-4-neon` reviewers)**:
  - **Round 1 on `1b8a09797f`**:
    - **C-Gate #1 (Extension Security & Packaging)**: `REVISE` (0 P0, 5 P1, 5 P2). All 5 P1 and 5 P2 fixed in `9591c7087b`:
      - P1-1: Reject ASCII control chars (`[\u0000-\u001f\u007f]`) before `new URL()`, require strict `^https?:\/\/` delimiter, reject ideographic/fullwidth dot separators (`[\u3002\uff0e\uff61]`), assert empty `username`/`password` and canonical IP literal post-parse. Folded P2-1 (`parseIpv6PartHextets` rejects embedded IPv4 before `::`; `fec0::/10` -> `private_or_loopback`; NAT64 `/48` RFC 6052 offset check) & P2-2 (exact match on `allowlistedPrivateHosts` unless `*.`).
      - P1-2: Detect Chromium MV3 optional `downloads`/`notifications` availability from `manifest.optional_permissions` (`supportsOptionalDownloads`/`supportsOptionalNotifications`) so Options toggle stays usable before opt-in; omit unsupported `"downloads"` from Firefox `optionalPermissions`. Folded P2-3 (fixed detached WebIDL method calls in `background.ts`).
      - P1-3: Skip non-Document `data:`/`blob:`/`about:blank`/`about:srcdoc` subresources in CDP `Network.*`, allow `about:srcdoc` in subframes, and propagate `allowFileScheme` consistently.
      - P1-4: Remove inert `"webRequest"` from Firefox `permissions` (no `host_permissions` per privacy contract); gate `webRequest` listeners on `capabilities.hasWebRequest` and await `readyPromise` in async handlers.
      - P1-5: Check `quarantinedHosts` in `isRequestHostAllowlistedForPrivate`, run `inspectUrl` on allowlisted private-IP matches, arm zero-buffer `Network.enable` + `Page.enable` on OOPIF child sessions, and stop event forwarding/overlay remount on CDP violation. Folded P2-4 (`hostEnabledNetwork` set post-`sendCommand`; suppress late `Network.*` when `!runtime`) & P2-5 (`browser.offscreen` in `lint-bundle.mjs`).
    - **C-Gate #2 (Rust `tab_batch` & 14k Snapshot)**: `REVISE` (0 P0, 3 P1, 5 P2). All 3 P1 and P2-1..4 fixed in `9591c7087b`:
      - P1-1: Extracted `crates/goat2-host-screen/src/screen/tabs/batch_compact.rs` (253 lines; `batch.rs` 863 lines; `batch_tests.rs` 999 lines) with `finalize_batch_result` hard `ctx.return_bytes` backstop (`reply_too_large`) across all 3 result return sites and size-bounded `BatchEffect::Unknown` error frames.
      - P1-2: Added RAII `BatchSiteNotesGuard<'a>` whose `Drop` releases undelivered `SiteNotesStore` origins on mid-batch cancellation or emergency stop.
      - P1-3 + P2-3: Hardened `resolveTabBatchSteps` in `crates/goat2-screen-cell/src/prelude.js` (strict plain dense array validation, explicit `for` loop, leave unknown/conflicting step keys untouched for `__checkArgs` + `tab.batch` rejection, null-prototype `wireMap`, `scroll` `direction`/`amount` normalization).
      - P2-1, P2-2, P2-4: Structural `preflight_batch_budget_info` in `tab_call.rs` before charging `CallBudget` / `note_tab_open`; honest effecting-step default verdict (`"unverifiable"`) + aggregated `finalVerdict`; `OMITTED_META_HEADROOM_BYTES` bumped to `40`.
  - **Round 2 on `9591c7087b`**:
    - **C-Gate #1**: **`APPROVE`** (0 P0, 0 P1; folded optional P2 hygiene note guarding `mainFrameId` update in `src/debugger.ts` with `source.sessionId === undefined`).
    - **C-Gate #2**: **`APPROVE`** (0 P0, 0 P1; folded optional P2 hygiene note rejecting conflicting duplicate shorthand + `args` keys in `prelude.js`).

## Decisions
1. **Single-source erasable TypeScript target manifest builder (`apps/chrome-extension/src/browserTargets.ts`)**: Node 22 runs `scripts/package-extension.mjs` and `scripts/lint-bundle.mjs` importing `browserTargets.ts` directly with zero duplication across Chromium, Firefox 128+, and Safari.
2. **Minimal contract & dispatch glue outside `tabs/`**: Kept outside-`tabs/` edits to exact compilation/contract requirements (`crates/goat2-host-screen/src/screen/tabs.rs`, `child/tab_call.rs`, `child/write_task.rs`, `supervisor.rs`, `app_port/tests.rs`, `packages/contracts/src/screenCode.ts`) because `leapfrog_tests.rs` enforces `TabMethod::route` <-> `packages/contracts/src/screenCode.ts` (`ScreenMethod`) parity and `app_port/tests.rs` enforces `__screen` <-> `prelude.js` parity. Zero lines touched in forbidden paths (`crates/goat2-host-core/src/`, `crates/goat2-host-cua/`, `apps/mobile/`, `apps/web/src/shell/`, `apps/web/src/settings/`).
3. **Host-side `allowlistedPrivateHosts` & `turn_item/sanitize.rs` deferred out of scope**: Both `crates/goat2-host-core/src/` and `crates/goat2-contracts/` are outside this lane's strict owned scope and are logged cleanly under Open Gaps.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/17c1904c` | Part90-WaveD (Neon) | Multi-browser extension packaging + DNS-rebinding/private-IP guard + `1..=25` browser batch + 14k compressed snapshot | `9591c7087b` + final polish commit on `2a3a8a6916` (2026-12-14) |

## Verification Proofs
Fresh verification on final branch tip (observed now):
- `pnpm --filter @goat2/chrome-extension typecheck` -> exit 0
- `pnpm --filter @goat2/chrome-extension test` -> exit 0 (10 test files, 81 passed, 0 failed)
- `pnpm --filter @goat2/chrome-extension build && pnpm --filter @goat2/chrome-extension lint:bundle && pnpm --filter @goat2/chrome-extension package:cws && pnpm --filter @goat2/chrome-extension package:all` -> exit 0 (deterministic archives with byte-for-byte `package:cws` == `package:chromium` SHA-256 parity)
- `cargo fmt --all -- --check` -> exit 0
- `cargo clippy -p goat2-host-screen -p goat2-screen-cell --all-targets -- -D warnings` -> exit 0 (0 warnings)
- `cargo test -p goat2-host-screen --lib` -> exit 0 (717 passed, 0 failed)
- `cargo test -p goat2-screen-cell` -> exit 0 (126 passed: 42 + 29 + 1 + 54, 0 failed)
- `pnpm -r typecheck` -> exit 0 (22 packages)
- `pnpm lint:oxlint` -> exit 0 (0 errors, 0 warnings)
- `pnpm check:ratchets` -> exit 0 (all ratchets pass)
- `python3 scripts/check-layers.py --manifests` -> exit 0 (65 crates, 0 violations)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`

`NOT RUN:`
- `apps/chrome-extension/e2e/run-e2e.ts` against live Chromium/Firefox/Safari browser binaries (unit + contract + bundle-lint + deterministic packaging verified; browser-binary E2E and manual Firefox/Safari Xcode converter install require interactive browser runtimes).
- `ci:*` opt-in GitHub Actions labels (`ci:rust-test`, `ci:rust-full`, `ci:web`): explicitly omitted per lane directive (`0 ci:* labels`, `merge=false`; Fast CI watched to green).

## Open Gaps
1. Host-core persistence & settings UI wiring for forwarding user-configured `allowlistedPrivateHosts` over native messaging (`crates/goat2-host-core/src/` was out of scope for this lane).
2. Add `"tab_batch" => "batch"` in `crates/goat2-contracts/src/turn_item/sanitize.rs` (outside owned scope for this lane; mirrors `phone_batch`).
3. Live browser-binary E2E verification on Firefox 128+ (`web-ext`) and Safari Web Extension (`xcrun safari-web-extension-converter`).
