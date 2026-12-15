# 2026-12-16 Thread Board in the right panel, and /board

Base: `7127eab00a` (goat2). Branch: `goat2_board_ux_right_panel_tab`.

## Decision

The web thread Board (Cycle 06) moves from a header button plus an overlay over the chat column into the right panel
as a singleton `board` surface beside Files and Browser. The chat column and composer stay visible and live beside it.

- Entry: the right panel launcher ("+" menu and empty state) offers **Board** (key O) only when `host_status.boardWs`
  is on and the thread is on this machine (`withBoardSurface`, `apps/web/src/board/boardPanel.ts`).
- `/board` in the thread composer toggles the panel to the Board tab and keeps the composer focused
  (`toggleThreadBoard` requests composer focus after the panel's own focus request).
- Needs-you count (lazy, `BoardTabCount.tsx`): after the Board tab's title; pinned to the header's panel toggle while
  the Board tab is not showing; as a "Board N" chip in the panel controls when the open panel has no Board tab.
- Close semantics: `BoardOverview` takes `visible`; a ref with a React 19 cleanup, attached only while visible, marks
  the board seen and releases attention holds in the commit that hides it (panel close including its animation, tab
  switch or close, thread change). The read position re-pins when the board is shown again. No new effect hooks.
- Escape closes an open Quick steer popover only; the tab and panel controls close the board.
- #6059: after a successful join, the "Joined" toast offers **Open board**: the parent thread opens with its Board tab.
- Below 980px the panel is the app's sheet for every surface; Board follows it (draft kept under it).

## Bundle (node apps/web/scripts/check-entry-bundle.mjs)

| state | base 7127eab00a gzip | head gzip | ceiling |
|---|---|---|---|
| entry JS | 1,422,457 | 1,422,401 (-56) | 1,428,000 |
| threads | 2,919,775 | 2,920,371 (+596) | 2,934,000 |
| threads with a terminal drawer | 2,956,672 | 2,957,268 (+596) | 2,960,000 |

Entry stays below base: the tab strings live in a lazy `boardTab` group imported only by right-panel modules (inside
that deferred chunk), `/board`'s description in a lazy `boardSlash` group with the slash list, the board helpers in
`boardPanel.ts` outside the entry, and `singletonSurface` returns `{ id: kind, kind }` instead of a per-kind switch.
No ratchet or budget was raised.

## Verification

- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm lint:oxlint`, `check-entry-bundle.test.mjs`: pass.
- Web unit (`pnpm test` in apps/web): 2 failures, both also red on base 7127eab00a (`HostedBrowserWebview.agentActive`
  i18n mock lacks `englishWebText`; `NewThreadToolbar` NEW-CHAT-MODEL-01), unrelated to this change.
- Playwright `apps/web/e2e/thread-board.spec.ts`: Light, Dark and the 900px sheet pass with 0 console/page errors.
- Observation: typing in the composer beside an open panel can log a benign "ResizeObserver loop completed" from the
  thread details card (`data-thread-details-panel=inline`); not a console or page error, not board code.

## Review (gpt-6.1-terra, high)

- Plan audit (A): FAIL with 3 P1; folded closed-state attention visibility and close timing, rebutted the <=980px
  docked criterion (the panel is the app's sheet there for every surface).
- Round 1 on `61e1caa108`: 1 P1, fixed in `1bbf0f0587`: the join toast's Open board used the sidebar's
  environment-scoped row key; it now opens the parent and its Board tab by `threadKey(target.id, target.machine)`.
  Regression in `apps/web/src/sidebar/useThreadParent.board.test.tsx` (fails with the old key, passes with the fix).
- P2, fix forward: under React StrictMode in development the visible-scoped ref is replayed once at mount, so its
  cleanup marks the board seen as of opening and releases (no) holds then; production builds do not replay refs, and
  the "new" divider is already pinned by that render.

## After merging goat2 `a7875d58aa` (PR conflict in BoardOverview.test.tsx, resolved by keeping both tests)

| state | goat2 a7875d58aa gzip | merged head gzip | ceiling |
|---|---|---|---|
| entry JS | 1,424,252 | 1,424,190 (-62) | 1,428,000 |
| threads | 2,922,201 | 2,922,696 (+495) | 2,934,000 |
| threads with a terminal drawer | 2,959,063 | 2,959,558 (+495) | 2,960,000 (442 B left) |

Web unit failures on the merged head (`HostedBrowserWebview.agentActive`, `NewThreadToolbar` NEW-CHAT-MODEL-01,
`BotVisualFollowUp`) fail the same way on goat2 `a7875d58aa`.
