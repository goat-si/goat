# Pre-Release P0 Security & Cross-OS Hotfix (B4 Browser Redaction/Egress/Evaluate Guard + D2 Win/Linux Clipboard Ownership)

## Goal

Close pre-release P0 browser secret-leak and security-bypass gaps (`B4`) and unlock Windows/Linux clipboard paste ownership (`D2`) without touching out-of-scope tracks (`B5`–`B7`, `D3`–`D4`, Stage 3 PR-6 web, Wave B S3 bot, B3 `ScreenTabOps`, or `goat2-phone`).

## Baseline & Audit Evidence

- Initial baseline: `origin/goat2` `b2d6a662b9d` (2026-12-11); merged latest `origin/goat2` `741584ee3a9`.
- Observed RED failures on baseline before fixes:
  - `apps/desktop/src/preview/RecordingRedaction.ts`: `decideLive` and `prepareRecordingRedaction` did not check `filledSecrets`, and CDP `send` had no command timeout (OOPIF hang could stall `tick()`/`cleanup()`).
  - `apps/desktop/src/preview/captureRedactionPage.ts` & `CaptureRedaction.ts`: `[contenteditable]` roots were not collected as fields, `-webkit-text-security` CSS masking was ignored, and secrets split across adjacent inline spans (or separated by whitespace text nodes) escaped `decideFrame`.
  - `apps/desktop/src/preview/automation/egressGuard.ts`: `onBeforeRequest` returned early when `webContentsId` was `undefined` or `< 0`, allowing ServiceWorker / SharedWorker requests to bypass agent egress policy.
  - `apps/desktop/src/preview/automation/cdpPayloadScrub.ts`: `x-api-key`, `sec-websocket-protocol`, and auth/CSRF/session token headers were absent from `SENSITIVE_HEADERS`.
  - `packages/secret-redaction/src/evaluateGuard.ts` & `crates/goat2-host-screen/src/screen/tabs/cookie_guard.rs` & `direct_cdp/evaluate_guard.rs`: `localStorage`/`sessionStorage`/`indexedDB`/`caches`/`Storage.prototype`/`navigator.credentials`/`performance.getEntries*`, template-literal interpolations, object aliasing, and dynamic bracket/reflection lookups bypassed `evaluate()` guards.
  - `crates/goat2-host-cua/src/cua/desktop/clipboard_owner.rs`: `system_change_count()` returned `None` on non-macOS hosts (100% paste lockout on Windows/Linux), `finish_copy` rejected multi-representation `+2..+4` copy deltas, and `crates/goat2-host-screen/src/screen/child/tab_call.rs` did not wire browser tab copy/paste chords into cell clipboard provenance.

## Decisions

1. **Single Rust Evaluate Guard**: Delegated `crates/goat2-host-screen/src/direct_cdp/evaluate_guard.rs` directly to `crate::screen::is_blocked_cookie_evaluate_expression` (`cookie_guard.rs` + `cookie_guard/tokenizer.rs` + `cookie_guard/aliases.rs`), mirroring `packages/secret-redaction/src/evaluateGuard*.ts` in lockstep.
2. **Synchronous Filled-Secret Live Redaction**: Added `AutomationSecretFence.onSecretsChanged` -> `RecordingRedaction.subscribeFilledSecrets` so registering a secret mid-recording synchronously raises `private` (`mark("filled-secret")`) until `apply(decideFrame(...), true)` re-masks all verified frames.
3. **Group-Atomic Split-Secret Redaction**: Preserved boundary whitespace (`leadingSep`) across inline text runs in `eachTextWithSep`, masked inline-block siblings on live DOM mutations, and evaluated `groupTexts` with `markSplitSecretNodes` in both `decideFrame` and `decideLive`.
4. **Chromium Resolver Alignment for Worker Egress**: Wired Electron's `session.resolveHost` as the default DNS lookup in `ensureSessionDispatcher` so tab and ServiceWorker/SharedWorker egress checks query Chromium's own network service and HostCache.
5. **Cross-OS Clipboard Provenance (`+1..+4`)**:
   - Windows: `windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber()` (`0` -> `None`, fail closed).
   - Linux: Pure-Rust Wayland `ext_data_control_manager_v1`/`zwlr_data_control_manager_v1` watcher with synchronous `wl_display.sync` flush (never calls `receive`, destroys offers, shuts down socket on timeout/drop) and X11 `dlopen` `XFixes` fallback with `Arc<OwnedFd>` `eventfd` wake + `XSync` flush.
   - `settle_copy`: Accepts `1..=4` (`MAX_COPY_CHANGE_DELTA`) only within a bounded `COPY_BURST_WINDOW_MS = 100` ms burst followed by a quiet confirmation poll; fails closed on racing writers or delta overflow.
   - `tab_call.rs` & `tabs.rs`: Refuses tab paste fail-closed when `AppEngine` is absent and re-checks `cell_owns_clipboard` immediately before `TabPort::call` via `TabClipboardPaste`.

## Active Branches / SHAs

| Branch | Scope | Commit SHA (date) |
|---|---|---|
| `goat2_p0-hotfix-b4-redaction-d2-clipboard` | Initial B4 + D2 implementation | `d390e787c63` (2026-12-11) |
| `goat2_p0-hotfix-b4-redaction-d2-clipboard` | Merge `origin/goat2` (`adee78d4042`) | `2b8d14db389` (2026-12-11) |
| `goat2_p0-hotfix-b4-redaction-d2-clipboard` | Independent C-Gate R1 fixes | `b2d92e81274` (2026-12-11) |
| `goat2_p0-hotfix-b4-redaction-d2-clipboard` | Independent C-Gate R2 hardening | `2516371341c` (2026-12-11) |
| `goat2_p0-hotfix-b4-redaction-d2-clipboard` | Merge `origin/goat2` (`741584ee3a9`) | `032e832519c` (2026-12-11) |

## Verification Proofs

Observed on `032e832519c` (with `CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=4`):

- `node --test apps/desktop/src/preview/{RecordingRedaction,CaptureRedaction,CaptureRedactionB4,CaptureRedactionFreeze}.test.ts apps/desktop/src/preview/automation/{egressGuard,cdpPayloadScrub,AutomationSecretFence}.test.ts` -> **61/61 passed**
- `pnpm --filter @goat2/secret-redaction test` -> **517/517 passed**
- `pnpm -r typecheck` -> **PASS** (exit 0)
- `pnpm check:ratchets` -> **PASS** (0 regressions)
- `node scripts/check-discipline.ts` -> **PASS** (`discipline: 0 finding(s)`)
- `cargo fmt --check` -> **PASS**
- `cargo test -p goat2-host-cua clipboard_owner` -> **14/14 passed** (including Wayland sync-flush and `settle_copy` burst fail-closed tests)
- `cargo test -p goat2-host-cua` (`paste_is_admitted_only`, `tab_copy_and_app_paste`, `a_paste_retried`, `finder_item_copy`) -> **4/4 passed**
- `cargo test -p goat2-host-screen` (`evaluate_guard`, `cookie`, `tab_call`) -> **18/18 passed**
- `cargo clippy -p goat2-host-screen -p goat2-host-cua --all-targets -- -D warnings` -> **PASS** (0 warnings)
- Independent C-Gate Review (`codex` / `gpt-6.1-terra`, `reasoningEffort: high`, 2 rounds): R1 identified 9 P1 + 1 P2; R2 confirmed resolution of missing-engine refusal, Linux sync barriers, split-span retention, and benign local-property false positives, and flagged 2 Linux cleanup P2s (Wayland timeout socket shutdown, X11 `wake_fd` `OwnedFd` lifetime) plus live-recording secret sync / split-group mutation / long-whitespace / long-alias-chain edge cases — all fixed in `2516371341c`.

**NOT RUN:**
- Native Windows (`GetClipboardSequenceNumber`) and native Linux Wayland/X11 desktop execution (macOS build host; Windows/Linux CI cross-checks run on GitHub Actions).
- Repo-wide `cargo test --workspace` (per local Mac resource protection policy; targeted crates verified).

## Open Gaps (Architectural Follow-Ups Beyond P0 Hotfix Scope)

1. **Sequence-counter-only clipboard provenance (`clipboard_owner.rs`)**: Allowing `+1..+4` without reading clipboard contents cannot distinguish an external copy landing inside the 100 ms burst window on platforms lacking a clipboard-owner PID API. Follow-up: investigate platform owner-PID heuristics where safe without breaking `OleFlushClipboard` or reading clipboard content.
2. **Relay-endpoint clipboard recheck (`tabs.rs` -> Desktop relay)**: Re-checking clipboard ownership at Desktop's actual CDP `Input.dispatchKeyEvent` call site requires adding an expected clipboard sequence contract field across `goat2-contracts` + Desktop IPC.
3. **DNS-to-TCP IP pinning (`egressGuard.ts`)**: `session.resolveHost` aligns validation with Chromium's resolver/HostCache, but Electron's `webRequest` API cannot pin the subsequent TCP socket IP against zero-TTL rebinding; full IP pinning requires a local egress proxy.
