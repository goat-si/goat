# Bot Chat MD/file right panel shrink-to-sliver and resize fix

## Goal
Fix the live Desktop Bot Chat right-panel regression (reported on v0.1.2 `1ae79a8`) where opening an `.md` file link in Bot Chat (`V1ThreadRightPanel`) could collapse the panel to a ~20px vertical sliver on Maximize / side-tab toggling and fail to drag-resize its left edge in overlay-sheet or narrow sidebar-open widths.

## Baseline & Audit Evidence
- Baseline: `fc119ed77b1` (`origin/goat2`), 2026-12-29.
- Reported symptoms (live user on v0.1.2):
  1. Right panel collapses to a ~20px vertical sliver on the right edge after toggling Maximize / side tabs.
  2. Dragging works on Bot Chat's normal inspector (`BotPanelDock`), but after clicking an `.md` link in the center of chat, dragging the panel edge fails / does not resize.
- Observed root causes in code:
  1. `apps/web/src/app/Workspace.tsx:608` wrapped `V1ThreadRightPanel` in `<V1Boundary style={{ display: "flex", flexDirection: "column", height: "100%", minWidth: 0 }}>` (no `flex`, defaulting to `flex: 0 1 auto` with `flex-shrink: 1`, and vertical main axis) and `apps/web/src/bot-home/SplitThreadLayout.tsx` had no `chatAway` prop to collapse `data-split-main` when `botDiffPanel.maximized` was true. Toggling Maximize removed `RightPanelResizeHandle` and set `PreviewPanelShell` to `width: 100%; flex-1` inside an auto-basis parent beside `flex: 1` chat, collapsing the panel to `20px` (reproduced RED in Chromium: `expected 20 to be greater than or equal to 1150`).
  2. In Bot Chat overlay-sheet widths (`981px`–`1117px` with 256px sidebar open, up to `1161px` with wider sidebar, or `981px`–`1023px` without sidebar), `Workspace.tsx` rendered `data-right-panel-overlay="true"` while still passing `siblingMinWidth={BOT_CHAT_MIN_WIDTH}` (`480px`) to `V1ThreadRightPanel`, clamping `maxWidth = Math.max(320, rowWidth - 480) = 320 === minWidth` (reproduced RED in Chromium: stuck at `320px` with 0px drag range).
  3. Below `980px`, `V1ThreadRightPanel` also triggered its own `RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY` (`(max-width: 980px)`) and portalled a second `<RightPanelSheet>` (no resize handle) inside `Workspace.tsx`'s already-modal `data-right-panel-overlay`.
  4. `apps/web/src/components/preview/RightPanelResizeHandle.tsx` lacked `[-webkit-app-region:no-drag]`, risking Electron frameless titlebar drag capture along the top edge.
  5. `apps/web/src/hooks/usePreviewPanelInlineSize.ts` did not guard `containerWidth <= 0` or initialize `maxWidth` from `container?.clientWidth` and `siblingMinWidth`.

## Decisions
- Match `ThreadMode.tsx:644-645` and `ThreadFrame.tsx:68` for Bot Chat's maximized right panel: `SplitThreadLayout` gains `chatAway` (`flex: "none"; width: 0; overflow: "clip"; inert; aria-hidden`), `V1Boundary` uses `display: "flex"` (row), `flex: botDiffPanelMaximized ? "1 1 0%" : "none"`, `maxWidth: "100%"`, `minWidth: 0`, `--workspace-topbar-height: "40px"`.
- Guard `botDiffPanelOpen` on `!splitThreadId && !ui.panelThreadId` (C-Gate Round 1 P1 catch) and `botDiffPanelMaximized` on `botPanelShown` so worker/split panes and docked→narrow transitions never strand `chatAway` on a hidden panel.
- Export `BOT_PANEL_SHEET_GUTTER = 16` from `apps/web/src/bot-home/botPanelLayout.ts` and pass `siblingMinWidth={botPanelSheet ? BOT_PANEL_SHEET_GUTTER : BOT_CHAT_MIN_WIDTH}` plus `disableSheet` on Bot Chat's `V1ThreadRightPanel` so overlay-sheet mode keeps a single inline panel with full left-edge drag range and full-row Maximize/Restore.
- `crates/goat2-host-core/src`: `+0L`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/9f7e6e57` | Bot Chat MD panel fix lane | `apps/web` Bot Chat right-panel layout & resize | committed locally on `fc119ed77b1` (2026-12-29) |

## Verification Proofs
- RED (before fix, on `fc119ed77b1`):
  - `pnpm --filter @goat2/web exec vitest run --project browser src/bot-home/BotChatFilePanelResize.browser.test.tsx` -> FAIL (`expected 20 to be greater than or equal to 1150` on Maximize; `expected 320 to be greater than or equal to 450` in 1080px overlay sheet).
- GREEN (after fix + Round 2 P1 fix):
  - `pnpm --filter @goat2/web exec vitest run --project browser src/bot-home/BotChatFilePanelResize.browser.test.tsx src/rightPanel/V1ThreadRightPanel.browser.test.tsx` -> PASS (2 files, 17/17 tests, exit 0).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/bot-home/SplitThreadLayout.test.tsx src/bot-home/BotHomePanelBreakpoint.test.tsx src/bot-home/botPanelFileOpens.test.ts src/components/preview/RightPanelResizeHandle.test.tsx` -> PASS (4 files, 19/19 tests, exit 0).
  - `pnpm --filter @goat2/web typecheck` -> PASS (exit 0).
  - `pnpm check:parity` -> PASS (exit 0).
  - `pnpm check:ratchets` -> PASS (exit 0).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified on final commit.
- Independent Code C-Gate review: Round 1 `CHANGES_REQUESTED` (1 P1 on `botDiffPanelOpen` precedence vs `panelThreadId`/`splitThreadId`, 3 P2s) -> fixed P1 + P2 #1 -> Round 2 `APPROVE` (zero P0/P1, fresh browser test 3/3 PASS).
- Visual proof: Light + Dark docked and maximized Chromium screenshots inspected and verified.
- NOT RUN: `cargo test --workspace` (zero Rust changes; `crates/goat2-host-core/src` +0L), full `pnpm --filter @goat2/web test` / `test:browser` suites (targeted suites ran), Electron desktop package build.

## Open Gaps
- P2 (non-blocking, fix-forward): In `usePreviewPanelInlineSize.ts`, `PREVIEW_PANEL_MAX_WIDTH_FRACTION` (`0.7`) still caps overlay-sheet drag width below `containerWidth - 16` on very narrow viewports (`600px–900px` with sidebar closed), though dragging (`320px..0.7*vw`) and Maximize (`100%`) both work cleanly.
