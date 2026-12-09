# Part 4 P4-E: webview warm-set cap and hibernation poster

## Goal
Fewer live background `<webview>` guests (renderer processes and GPU IOSurfaces) without losing browsing state,
agent automation or visual continuity: at most 3 warm idle guests, idle guests sleep after 90 s, and a woken tab
shows its last redacted frame until its page is back. Hidden UI layers stop holding GPU surfaces.

## Baseline & Audit Evidence
Baseline `origin/goat2` 9c58a4f523 (2026-12-09).
- Inferred from code: the warm set lives in the web app, not desktop:
  `apps/web/src/v1/seam/goat2/browser/browserWarmSet.ts` (cap 6, TTL 240 s), consumed by `Goat2BrowserHost.tsx`,
  which folds visible surface, capture activity, recordings, loading, audio, downloads, PiP, unresponsive, capture
  and controller into `protected`, and agent tabs into `agentOwned`.
- Inferred: hibernation already existed (renderer reserve -> begin -> stop recording -> finish; desktop
  `TabLife.ts` reservation, guest destroyed on finish). No poster existed: a woken tab showed a blank guest.
- Inferred: a hidden guest only paints while it holds browser-surface activity (`usePreviewBridge.ts`
  createCaptureActivity), and that activity also protects the tab, so a published capture during hibernation
  would cancel its own hibernation and loop.
- Inferred: GPU layers kept while hidden: `ComposerBannerStack.tsx` collapsed stack (`transform-gpu
  will-change-transform` while `invisible`), `ZoomIndicator.tsx` (mounted opacity-0 `backdrop-blur` per browser
  tab), `V1PullRequestsRow.tsx` row actions (opacity-0 `backdrop-blur-xs` on every row). Global glass utilities in
  `index.css` are already switched off for opaque/reduced transparency; dialogs and sheets mount only when open.

## Decisions
- Cap 3 / TTL 90 s (owner brief). Protection rules unchanged; tests pin them.
- The poster is taken inside the begun idle-close reservation (new IPC `desktop:preview-capture-idle-poster`,
  `Manager.captureIdleTabPoster`), so no agent step or other capture reaches the tab meanwhile. Main gates it on
  `TabLife.activeIdleCloseGuest`, http(s) only, not a sign-in/payment host.
- Privacy is fail closed and reuses the one secret ruleset: the screenshot redaction pipeline runs, and
  `CaptureRedaction.sensitive()` (any field or text the ruleset hid, text past the budget, any frame not verified and
  shown, a sign-in/payment subframe, a navigated frame) makes the poster null instead of a masked poster.
- The poster capture is quiet (`startFrameCapture` quiet + allowClosing, poster path only): publishing
  `capturing` would protect the tab and cancel the hibernation. The renderer makes the guest paint for it with a
  local flag in `HostedBrowserWebview` that is not surface activity.
- Poster = JPEG <= 640 px wide, <= 256 KiB, validated in the renderer (`browserTabPosters.ts`), kept only when
  the hibernation committed, drawn over the woken guest until it stops loading, fails its main frame or the person
  presses in it; forgotten when the tab closes.
- `TabLife.ts` stays under the 1000-line ratchet by reusing `activeIdleCloseGuest` in `finishIdleTabClose`
  (same checks).
- PR row actions keep keyboard focus (no `invisible`): only the blur turns off while transparent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part4_p4e_webview_warmcap_poster | P4-E lane | warm set, poster, hidden GPU layers | c39cc1f061 (2026-12-09) |

## Verification Proofs
On 80e915f51e/c39cc1f061 (observed now):
- Failing first: warm-set tests failed 5/8 on the old constants (cap 6, 4 min); desktop poster tests failed on the
  stashed old implementation (`sensitive` missing, `IDLE_POSTER_MAX_WIDTH` export missing). All pass after.
- `pnpm --filter @goat2/desktop typecheck` exit 0; `pnpm --filter @goat2/web typecheck` exit 0.
- `apps/desktop: pnpm test` -> 1186 tests, 0 fail, 5 skipped (pre-existing skips).
- `apps/web: vitest --project unit src/v1/seam/goat2/browser src/v1/browser src/v1/seam/goat2/forge
  src/v1/components/chat/ComposerBanner` -> 48 files, 306 tests passed.
- `pnpm check:ratchets` pass (file-lines-over-1000 14/14); `node scripts/check-discipline.ts origin/goat2 HEAD`
  -> 0 findings.
- NOT RUN: Electron app run on macOS (real poster pixels, GPU/IOSurface memory before/after) - this lane machine is
  Linux without the packaged app; Playwright/browser-project vitest suites; Rust (no Rust touched).

## Open Gaps
1. Measure renderer/GPU memory with 6+ idle tabs on macOS before/after (packaged Dev app) and attach numbers.
2. Confirm on macOS that the quiet poster capture of a hidden guest paints (renderer paint flag) and is not
   frozen mid-capture; a failure only means no poster (null), never a stuck hibernation.
