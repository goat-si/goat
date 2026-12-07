# 2026-12-07 Browser popup screenshots, capture redaction false positives, stale-generation guidance, and floating preview ghost/flicker fixes

Lane `goat2_neon_browser_popup_shot_and_redaction`. Base: `origin/goat2` `91f148c7bcc`.

## Goal
Resolve five live browser-automation and floating-preview bugs discovered during Naver (`www.naver.com`) and Daum (`www.daum.net`, `v.daum.net`, `shoppinghow.kakao.com`) stress testing without weakening any secret/password/OTP/payment/cookie/subframe redaction invariants:
1. **BUG 1 (P1)**: Managed popup (`:popup:<n>`) `observe({ screenshot: true })`, `screenshot()`, `capture()`, and `live_frame` fail with `tab_closed`, plus sibling popup lifecycle bugs (`navigate`, `goBack`/`goForward`, self-close secret-fence leak, control-session leak).
2. **BUG 2 (P2)**: Capture-time screenshot redaction false positives (`redaction_refused`) on modern pages with CSS transitions, detached shadow roots, non-flat-tree elements (such as `display: none` iframes), SVG metadata/text, unshown subframes, or genuinely removed subframes.
3. **BUG 3 (P1)**: `stale_generation` refusal guidance in host-screen directed agents to rebind `screen.tab(...)` in a loop instead of calling `tab.observe()` first (which clears `AutomationCollabGuards.freshObserveRequired`).
4. **BUG 4 & BUG 5 (P0/P1)**: Closed/prior-domain popup or unscoped browser cards lingered as dimmed ghost floating preview cards that subscribed to unscoped `live_frame` (`tabId: undefined`), stealing the live tab's frames and repeatedly running `CaptureRedaction` (`iframe { visibility: hidden !important }`) against the live `<webview>`, making cross-origin ad iframes flicker every 500 ms.

## Baseline & Audit Evidence
- **Observed live** (on baseline `91f148c7bcc`):
  - Opening `https://www.naver.com/`, clicking a `<a target="_blank">` link spawned `:popup:1`; `tab.status()` and text `tab.observe({ interactiveOnly: true })` succeeded while `tab.screenshot()` and `tab.observe({ interactiveOnly: true, screenshot: true })` both failed with `tab_closed`.
  - DOM inspection on `https://www.naver.com/` showed 11 iframes including a `display: none` `#rfs-iframe` (`https://search.naver.com`), and `https://www.daum.net/` showed cross-origin ad iframes (`safeframe.googlesyndication.com`, `t1.kakaocdn.net`, `doubleclick.net`).
- **Reported** (coordinator stress test on `2026-12-07`, screenshots inspected):
  - `:popup:<n>` screenshots failed 5/5 on Naver and 3/3 on Daum.
  - Full-viewport `observe({ interactiveOnly: true, screenshot: true })` hit `redaction_refused` on `naver.com` and `shoppinghow.kakao.com`.
  - `listTabs() -> screen.tab(entry) -> tab.navigate(...)` looped on `stale_generation` when `freshObserveRequired` was active because `refusal_step("stale_generation")` instructed taking the tab again instead of `tab.observe()`.
  - With only one live `v.daum.net` tab open, a dimmed ghost `kakao.com` card painted `v.daum.net`'s live JPEG frames while the right-rail cross-origin ad iframe flickered in the top `v.daum.net` card.
- **Inferred from code**:
  - `apps/desktop/src/preview/TabLife.ts` (`requireWebContents`, `navigate`) and `apps/desktop/src/preview/Screencast.ts` (`startFrameCapture`, `capturePageWithRetry`, `captureRedactedUnlocked`, CDP fallback) only checked `TabStore`, throwing `PreviewTabNotFoundError` / `PreviewWebContentsNotFoundError` for managed popups -> `Manager.ts` mapped them to `null` -> `AutomationActions.ts` returned `tab_closed`.
  - `apps/desktop/src/preview/captureRedactionPage.ts` and `apps/browser-helper/src/screenshotRedactionPage.ts` omitted `transition: none !important; animation: none !important; forced-color-adjust: none !important;`, lacked disconnected shadow-root pruning / non-flat-tree (`display: ""` + 0 client rects) checks, checked `SKIPPED_PARENTS` case-sensitively, and lacked `SVGElement` inline-mask support on desktop.
  - `apps/desktop/src/preview/CaptureRedaction.ts` and `apps/browser-helper/src/screenshotRedaction.ts` aborted top capture when an unshown subframe failed `verify()` or when a subframe was genuinely removed (`Page.frameDetached`), and did not skip user-agent shadow roots or unknown `contentDocument`s.
  - `crates/goat2-host-screen/src/screen/supervisor.rs` (`clean_tab_id`) and `apps/web/src/host/agentCursor.ts` (`extractRuntimeTabId`) required 4-tuple IDs to end with `]`, dropping `:popup:<n>` `tabId`s so popup targets became tabId-less cards.
  - `apps/web/src/v1/seam/goat2/preview-sessions/useComputerUseSessions.ts`, `PreviewSessionStack.tsx`, and `PreviewSessionPicture.tsx` allowed stopped unscoped browser cards (`keepLive: true`, `!tabId`) and stopped locally hosted tabs to subscribe to `live_frame`.

## Decisions
- **Hidden popup CDP fast path**: Hidden managed popups (`show: false, paintWhenInitiallyHidden: true`) capture directly via redacted CDP `Page.captureScreenshot` inside `CaptureRedaction` (still running `prepareCaptureRedaction`, `confirmPreviewPaint`, pre-capture `verify()`, bounded timeout, post-capture `verify()`, and `cleanup()` in `finally`), avoiding 12.5 s `wc.capturePage()` stalls while preserving full redaction parity.
- **Strict fail-closed redaction invariants (hardened further in Local Review R1)**:
  - Keep `postCapture` `result.forced > 0` refusal in `apps/browser-helper/src/screenshotRedaction.ts`.
  - Never add `DEFS` or `SYMBOL` to `SKIPPED_PARENTS` so SVG `<use>`-referenced `<text>` secrets cannot bypass masking; verify `<foreignObject>` with HTML text properties rather than SVG-only `fill`/`stroke`.
  - Allowlist `Page.frameDetached` `reason === "remove"` strictly (never `!== "swap"`), clear `detachedFrames` on `Page.frameAttached`, and track `Page.frameNavigated` so shown frames that navigate before detaching always fail closed with `verification-mismatch`.
  - Fail closed (`null`) on `authorizedLoopbackOrigin` when `openerTab` is not found in `AutomationPopupBridge.ts`, and throw `PreviewTabNotFoundError` in `TabLife.navigate` for missing `:popup:` IDs so `TabStore` is never polluted.
  - Fold `!unscopedStoppedBrowser` into `canWatch` and `fallbackSrc` in `PreviewSessionPicture.tsx` so stopped unscoped browser cards never retain stale live pixels.
- **1000-line ratchet hygiene**: Extracted `apps/desktop/src/preview/TabLifePopupHelpers.ts`, `apps/desktop/src/preview/PopupScreenshot.test.ts`, and helper functions in `AutomationPopupBridge.ts` / `AutomationLeaseHelpers.ts` so `TabLife.ts` (996 lines), `AutomationPorts.ts` (996 lines), and `Screencast.test.ts` (885 lines) stay within the 1000-line budget.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_browser_popup_shot_and_redaction` | Pure Neon Browser Fix Lane | Bugs 1–5 (popup screenshots/lifecycle, capture redaction FPs, stale_generation nextStep, ghost card & ad-iframe flicker) | Ready for PR (based on `91f148c7bcc`, 2026-12-07) |

## Verification Proofs
- Red-First failures observed before fixes across Desktop (`Screencast.test.ts`, `TabLife.test.ts`, `AutomationPopupBridge.test.ts`, `CaptureRedaction.test.ts`), Browser-Helper (`p0RedactionAndTimeout.test.ts`, `guardAndRedactionRegression.test.ts`), Rust (`goat2-host-screen`), and Web (`agentCursor.test.ts`, `useComputerUseSessions.test.tsx`, `PreviewSessionLiveFrames.test.tsx`, `PreviewSessionStack.test.tsx`).
- Fresh full verification green after all Round 1 security-review fixes and ratchet splits:
  - `pnpm -r typecheck`: exit 0 across all workspace packages.
  - `pnpm check:ratchets`: exit 0 (`file-lines-over-1000: 15 / 15`).
  - `python3 scripts/v1-lift.py --check`: `0 problems`.
  - `node scripts/check-discipline.ts origin/goat2`: `0 finding(s)`.
  - `apps/desktop`: `node --test src/preview/*.test.ts src/preview/automation/*.test.ts src/screen/*.test.ts` -> exit 0 (0 failures).
  - `apps/browser-helper`: `pnpm --filter @goat2/browser-helper test` -> 20 files, 122 passed.
  - `apps/web`: `vitest run src/host/agentCursor.test.ts src/v1/seam/goat2/preview-sessions/` -> 22 files, 142 passed.
  - `crates/goat2-host-screen`: `cargo fmt --check`, `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`, `cargo test -p goat2-host-screen --lib` -> 253 passed, 0 failed, `0` `.dSYM` bundles.
- Local Independent Review (`gemini-4-neon`, high):
  - Round 1: `REQUEST_CHANGES` (3 P0, 3 P1, 4 P2) — all 10 findings fixed and verified.
  - Round 2: **`APPROVE`** (zero P0/P1 remaining).
- NOT RUN: load/flake stress loops (daily workstation policy), packaged Electron E2E rebuild / live packaged app restart, Windows/Linux native runs (covered by CI).

## Open Gaps
- PR open against `goat2` and awaiting Fast CI green + maintainer merge.
