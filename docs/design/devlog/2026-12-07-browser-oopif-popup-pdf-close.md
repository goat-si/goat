# Neon Hotfix Lane 2: Browser Child-Frame/OOPIF (BD-201), Popup Polish (BD-210), Inline PDF Read (BT-K09), and Close Ghost (BD-101)

## Goal
Ship verified, regression-tested fixes for four browser automation reliability gaps on `goat2_neon_browser_oopif_pdf`:
1. **`BD-201`**: Same-process non-sensitive cross-origin frames (e.g. `pcmap.place.naver.com` inside `map.naver.com`), `about:blank`/`srcdoc` parent-origin inheritance, per-child-frame `Accessibility.getFullAXTree`, wired `collectSafeOopifObservations` + `frameId -> sessionId` action routing on desktop while keeping `isSensitiveOopifOrigin` fence intact, plus headless `apps/browser-helper` child-frame parity.
2. **`BD-210`**: Preserve `isPopup` metadata (`isPopup`, `openerTabId`, `adopted`, `hidden`) after adopt, reconcile `listTabs()` URL vs `observe()` URL consistency, and accept `listTabs()` entries cleanly in `screen.tab(...)` without `invalid_argument`.
3. **`BT-K09`**: Detect inline PDF documents (`application/pdf` / Chromium PDF embed) in `read_page` and return readable PDF text or clear structured PDF metadata + byte size + `tab.fetch()` guidance instead of 0B empty output.
4. **`BD-101`**: Synchronously remove closed tabs from the agent tab registry before `closeAgentTab` resolves so `listTabs()` immediately reflects 0 closed tabs (no 500ms stale ghost).

## Baseline & Audit Evidence
- **Base commit**: `13216bdf7a` (`origin/goat2`), **Date**: 2026-12-07.
- **Disk preflight (observed now)**: `scripts/disk-preflight.sh` -> ok, 434 GB free, kache 2.4.0 daemon running.
- **Red-first proofs (observed before implementation)**:
  - `node --test apps/desktop/src/preview/automation/BrowserOopifHotfix.test.ts` -> 5/5 failed on real bugs (`BD-201` pcmap dropped as `cross_origin`, `about:blank` child missing, `BD-210` `isPopup === undefined` after adopt, `BT-K09` `totalBytes === 0`, `BD-101` closed tab ghost remained in `listTabs()`).
  - `pnpm --filter @goat2/browser-helper exec vitest run test/childFramesAndPdf.test.ts` -> 2/2 failed in real headless Chromium (child iframes not walked, inline PDF `read_page` returned `text: ""`).
  - `cargo test -p goat2-screen-cell bd_210` -> 1/1 failed (`"tab query does not take adopted. It takes tabId, url, mentionId, identity; nothing was sent."`).

## Decisions
- **Merge hygiene**: `apps/desktop/src/preview/automation/Observation.ts` lines 460-505 (`maskAcrossSlots`, owned by Lane 1) left completely untouched; only 4 lines added (lines 94, 143, 397) for closed-set `contentType?: "application/pdf"`.
- **Sensitive OOPIF fence**: Reused `isSensitiveOopifOrigin` across `ObservationDraftBuilder.ts`, `OopifRouting.ts`, and `apps/browser-helper/src/observation.ts` + `pageFrames.ts`.
- **Zero unapproved npm deps**: Implemented zero-dep inline PDF detection, bounded FlateDecode + literal-string text extraction via Node built-in `node:zlib` (`MAX_INFLATED_STREAM_BYTES = 256 KiB`, `MAX_PDF_STREAMS = 128`), and structured metadata + byte size + `tab.fetch()` fallback.
- **Ratchet compliance**: Extracted `OopifRouting.ts`, `InlinePdfRead.ts`, `pageFrames.ts`, `inlinePdf.ts` so all modified TS/JS files stay under 1000 lines (`file-lines-over-1000: 15/15`) and zero non-null assertions were added (`non-null-assertions: 319/320`).

## Verification Proofs (Observed Now on Final Tree)
- `scripts/disk-preflight.sh` -> exit 0 (434 GB free, kache 2.4.0 ok).
- `pnpm --filter @goat2/desktop test` -> exit 0 (1047 tests, 1046 passed, 0 failed, 1 pre-existing platform skip; includes 5/5 new `BrowserOopifHotfix.test.ts`).
- `pnpm --filter @goat2/browser-helper test` -> exit 0 (19 test files, 109/109 passed including real headless Chromium child-frame + inline PDF + `securityHardening.test.ts`).
- `cargo test -p goat2-screen-cell` -> exit 0 (136/136 passed across unit + integration binaries, including new `bd_210_screen_tab_accepts_list_tabs_entry_and_rejects_unknown_keys`).
- `cargo test -p goat2-host-screen select_tab` -> exit 0 (2/2 passed).
- `pnpm -r typecheck` -> exit 0 (all 43 workspace packages).
- `pnpm check:ratchets` -> exit 0 (all 19 ratchets pass; `file-lines-over-1000: 15/15`, `non-null-assertions: 319/320`).
- `cargo fmt --check` -> exit 0.
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
- NOT RUN: full workspace `cargo test --workspace`, Playwright desktop Electron e2e, full CI (`workflow_dispatch`).

## Open Gaps / Residual Risks
- Scanned/image-only or encrypted/CID-font PDFs without embedded ASCII/UTF-16BE text streams return structured metadata + byte size + `tab.fetch()` / `tab.screenshot()` guidance rather than OCR.
- Electron renderer live-webview manual smoke against live Naver Map / Daum Postcode / ArXiv PDF was not run inside this headless lane; covered by protocol-faithful CDP flattened-session unit tests (desktop) and real headless Chromium integration tests (`@goat2/browser-helper`).

## Round 1 P0/P1 Security Review Fixes (2026-12-07)

All 4 P0/P1 blockers + 2 P2 polish items from Independent Round 1 Security Review resolved with red-first regression proofs:

1. **[P0] Sensitive/opaque/missing ancestor iframe fence bypass via `about:blank`/`about:srcdoc`**:
   - Fixed in `apps/desktop/src/preview/automation/ObservationDraftBuilder.ts`, `apps/desktop/src/preview/automation/OopifRouting.ts` (`collectChildFrameAxNodes`, `collectSafeInProcessFrameIds`, `createOopifStitcher`), and `apps/browser-helper/src/pageFrames.ts`.
   - Full ancestor-chain origin resolution walks `frameTree` / `parentFrame()` up to root, failing closed to `null` if ANY ancestor is missing, omitted, opaque, or sensitive, and checking `effectiveOrigin` + concrete URLs against `isSensitiveOopifOrigin`.
   - Red-first tests: `BrowserOopifSecurityFixes.test.ts` (`P0-1`) & `apps/browser-helper/test/childFramesAndPdf.test.ts` (`P0-1`) — failed before fix (leaked blank/srcdoc children of `https://js.stripe.com` and `data:` parents), pass after fix.

2. **[P0] Secret redaction & `DeliverySession` bypass on extracted Inline PDF text + missing `isSecretFenced` gate**:
   - Fixed in `apps/desktop/src/screen/InlinePdfRead.ts` (`preparePdfFetchText`), `apps/desktop/src/preview/automation/AutomationPort.ts`, `apps/desktop/src/preview/automation/AutomationActions.ts`, `apps/desktop/src/screen/ScreenTabExtras.ts`, `apps/browser-helper/src/inlinePdf.ts`, `apps/browser-helper/src/tabFetch.ts`, and `apps/browser-helper/src/tabActions.ts`.
   - Inline PDF text extraction now runs **before** `DeliverySession` (`maskAndAdmitStrings`) on desktop and **before** `redactText` + `createDynamicSecretRedactor` in `browser-helper`, with `redaction_refused` propagated fail-closed; `browser-helper` `read_page` now enforces `isSecretFenced` before & after `executeTabFetch`.
   - Red-first tests: `BrowserOopifSecurityFixes.test.ts` (`P0-2`) & `apps/browser-helper/test/childFramesAndPdf.test.ts` (`P0-2`) — failed before fix (raw static `ghp_...`, `sk_live_...` hex, and dynamic cookie/thread secrets leaked from `/FlateDecode` streams), pass after fix.

3. **[P1] ReDoS event-loop freeze in `extractTextFromContentStream`**:
   - Fixed in `apps/desktop/src/screen/InlinePdfRead.ts` and `apps/browser-helper/src/inlinePdf.ts`.
   - Replaced `/\bBT\b([\s\S]*?)\bET\b/g` with strictly O(N) `findPdfToken` linear scanning (breaking immediately when no closing `ET` exists), added O(N) guard for unclosed `<` hex tokens, and replaced `/\/Filter\b[\s\S]*?\/FlateDecode\b/` with linear substring checks.
   - Red-first tests: `"BT ".repeat(20_000)` dropped from ~135ms to < 1ms (`0.56ms` desktop / `0ms` browser-helper).

4. **[P1] Fail-open `frameId` routing to main frame + leaked CDP sessions (`OopifRouting.ts`)**:
   - Fixed in `apps/desktop/src/preview/automation/OopifRouting.ts` and `apps/desktop/src/preview/Manager.ts`.
   - `OopifRouting` now tracks safe in-process `frameId`s (`setInProcessFrames`) per tab from `observeSources`, fails closed (throws stale/disallowed frame error without touching the main frame) for unknown/detached/sensitive `frameId`s, calls `Target.detachFromTarget` on `dropSession`/`clearTab`/`clearAll`/`setTabRoutes` eviction, and only retries attach on actual session-detached errors (never stale `backendNodeId`).
   - Red-first test: `BrowserOopifSecurityFixes.test.ts` (`P1-4`).

5. **[P2] Polish**:
   - `scrubPopupUrl` in `AutomationPopupBridge.ts` and `apps/browser-helper/src/tabPopups.ts` now strips query/fragment on non-http(s) URLs (`about:blank?...#...`, custom schemes).
   - `createManagedPopupRegistry({ onUnregister })` in `PopupLifecycle.ts` wired in `Manager.ts` to call `oopifRouter.clearTab(popupTabId)` when popups close/destroy.

### Round 1 Fix Verification Proof
- `scripts/disk-preflight.sh`: ok (444 GB free, kache 2.4.0 healthy)
- `pnpm --filter @goat2/desktop test`: 1051 passed, 0 failed, 1 skipped (pre-existing platform skip)
- `node --test apps/desktop/src/preview/automation/BrowserOopifSecurityFixes.test.ts apps/desktop/src/preview/automation/BrowserOopifHotfix.test.ts`: 10/10 passed
- `pnpm --filter @goat2/browser-helper test`: 113/113 passed across 19 files (including real headless Chromium)
- `cargo test -p goat2-screen-cell`: passed (0 failed)
- `cargo test -p goat2-host-screen select_tab`: 2/2 passed
- `pnpm -r typecheck`: passed across all 43 packages
- `pnpm check:ratchets`: 19/19 passed (`file-lines-over-1000: 15/15`, `non-null-assertions: 319/320`)
- `cargo fmt --check`: passed
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- `git diff -U0 origin/goat2 -- apps/desktop/src/preview/automation/Observation.ts`: confirmed lines 460–505 (`maskAcrossSlots`) untouched.
- `NOT RUN`: full Electron packaged UI e2e and full Rust workspace CI (manual batch-only per CI policy).

## Train 2 Integration Merge with `origin/goat2` @ `e5dd657e11` (2026-12-07)

Merged latest `origin/goat2` (`e5dd657e1169`, Train 1 incl. Hotfix 1/3/4/5) cleanly into `goat2_neon_browser_oopif_pdf` via `git merge origin/goat2` (no force-push) at commit `e79cec521ee99f59750e4ec9bdfdf9fc3ab3bed6`:

- **Resolved 4 conflicted files (7 hunks) with 0 lines lost from either Hotfix 1 or Hotfix 2**:
  - `apps/desktop/src/preview/automation/AutomationActions.ts`: preserved `!isDialogOpen &&` guard (Hotfix 1) + `options.frameId` forwarding to `probeElementState` (Hotfix 2).
  - `apps/desktop/src/preview/automation/AutomationPort.ts`: preserved `frameId?: string` on `actionProbe` (Hotfix 2) + `pendingDialog?` (Hotfix 1).
  - `apps/desktop/src/preview/automation/AutomationPorts.ts`: preserved `type ObservationDraft` import + `frameId?: string` on `uploadFiles`/`selectOption`/`selectTextInNode` + `cdpParams`/`rawFrameId` routing (Hotfix 2) + `evaluateExpression` `{ error: "evaluation_failed", syntaxError }` union + `raceCdpSendWithDialog` wrapper (Hotfix 1).
  - `apps/desktop/src/screen/ScreenTabOps.ts`: preserved `verifyTarget`/`verifyTargetOpts` with `frameId` (Hotfix 2) + `dialogBefore`/`hadDialogBefore`/`checkPendingDialogOutcome` (Hotfix 1).
- **Ratchet hygiene on auto-merged files**: compacted interface/fetch formatting in `Observation.ts` (1003 -> 998 lines, Hotfix 1 `maskAcrossSlots` untouched) and `AutomationDomHelpers.ts` (1008 -> 995 lines) so `file-lines-over-1000` stays strictly at `15 / 15`.

### Fresh Verification on `e79cec521ee99f59750e4ec9bdfdf9fc3ab3bed6`
- `scripts/disk-preflight.sh`: ok (445 GB free, kache 2.4.0 healthy)
- `pnpm --filter @goat2/desktop test`: 1063 passed, 0 failed, 1 skipped (all Hotfix 1 + Hotfix 2 tests green)
- `pnpm --filter @goat2/browser-helper test`: 113/113 passed across 19 files (including real headless Chromium)
- `cargo test -p goat2-screen-cell`: passed (0 failed, including `bd_210` & `review_regressions` 48/48)
- `pnpm -r typecheck`: 43/43 packages passed
- `pnpm check:ratchets`: 19/19 passed (`file-lines-over-1000: 15/15`, `non-null-assertions: 319/320`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
