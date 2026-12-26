# Bot Home sidebar dock

## Goal

Keep the roster at the top. Put the computer, search, App Connections and New bot in one fixed row below it. Show the full machine name and count on hover, keyboard focus and entry to Machines. Show a text notice above the row when disconnected.

## Baseline and audit

On `feat/bot-home-connectors-ux` at `d33a7cc62afad22a5ed5248e7528d4cd531c457f`, `apps/web/src/app/Workspace.tsx:565–567` mounted two launchers. Only the top one had the prewarm target in `apps/web/src/bot-home/BotSidebar.tsx:180–188`. Chromium captured both on the 2R-1 scene at 236 and 168 px. Machines showed the individual states without a total.

The owner’s updated layout supersedes the two entries in [the December 23 decision](2026-12-23-bot-home-connectors-ux.md#decisions). GOAT 1 at `bd37d35b33`, `apps/web/src/components/goatBot/GoatBotSidebarTabs.tsx:94–115`, puts New bot after the member roster. This change reuses the GOAT 2 controls. There is no new v1 lift.

## Decisions

- Keep the search field mounted. A compact computer icon leaves room to type at minimum width. Use a four-square glyph so only New bot has a plus.
- Keep the connector and sign-in subscriptions behind the deferred import. Show one attention dot when an app needs another sign-in.
- Keep the machine count out of the window title. The title can truncate after a long machine name. Use a wrapping summary on the Machines destination reached from Bot Home.

Chromium reproduced four failing Machines flows on the parent using the obsolete “Computers” button name in `apps/web/e2e/demo-presets.spec.ts:11` and `apps/web/e2e/ux-color-controls.spec.ts:24`. All four passed in temporary copies matching the actual localized accessible name, with all other expectations intact.

A cold-load Playwright probe on the same base held the live watcher request until keyboard focus reached the dock launcher. Completing the request detached the focused button. Aborting the request left the launcher usable. Keep the button mounted throughout both paths and defer only the sign-in watcher.

## Branch and review

The parent landed as `03421d9fa5` while this work was in progress. The coordinator approved targeting `goat2` after the parent branch was deleted. On branch `goat/21cb2900`, `git range-diff d33a7cc62a..641dc06041 9c4a181538..212276a460` marked both patches equal. The resulting changes are `fc83e0a075` (dock) and `212276a460` (open the sidebar in the 768 px browser test). No parent edits.

Independent plan audit, code review at `2727e68ac3` and carry review at `212276a460` each reported zero P0 and zero P1. The latter checked the current Workspace selectors and the narrow test setup.

## Verification

Four updated BotSidebar tests failed on the unchanged parent. They caught the header, missing docked New bot, missing disconnected notice and missing Machines summary. On `212276a460` the following commands passed.

- `pnpm --filter @goat2/web test BotSidebar.test.tsx AppConnectionsDialog.test.tsx deferredSurface.test.tsx BotHomeRestartHydration.test.tsx SettingsRouteContent.test.tsx usePerceivedPerfPrewarm.test.tsx perceivedPerfPrewarm.test.ts` passed 71 tests.
- `pnpm --filter @goat2/web test:browser BotSidebarPinnedWidth.browser.test.tsx BotSidebarSignals.browser.test.tsx MainSurfacesPolish.browser.test.tsx TitlebarWcoLayout.browser.test.tsx cornerSurfaces.browser.test.tsx` passed 34 tests. The desktop bridge fixture checked the macOS 94 px inset and the first tile below the draggable titlebar. The touch fixture checked three 44 px button heights.
- `pnpm --filter @goat2/web exec playwright test e2e/boards.spec.ts e2e/demo-presets.spec.ts e2e/ux-color-controls.spec.ts --grep 'icons are real icons|demo=phone|demo=lan-off|R6 connections on this network contrast' --workers=1` passed all eight scenarios. An earlier two-worker run timed out with the Machines view still loading in the LAN preset. No timeout or assertion changed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings. The original comparison to `origin/feat/bot-home-connectors-ux` also reported zero findings before the carry.

## Design checks

Search is the only raised surface. The dock uses neutral icon buttons, with color reserved for status. The attention dot takes no layout space. The 168 px variant frees room for typing by dropping the decorative magnifier and retains the search label. The order is identical by keyboard and on screen. The dock stays outside the scrolling roster. Touch keeps the three main buttons 44 px tall.

The PR pairs the English light and Korean dark Chromium fixtures on the parent with captures on the final head. The local executable override used the installed Chromium headless shell build 1255 because Playwright's default build 1259 was absent.

NOT RUN: native Electron or device builds, the full workspace suite, and opt-in CI. The change targets the web sidebar.

`pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/web check:entry-bundle` exited 0 on `212276a460`. The bots route used 7,142,281 bytes raw and 2,290,521 bytes gzip against ceilings of 8,450,000 and 2,593,000. The emitted import graph contained the launcher in the initial bots frame and a dynamic edge to the watcher. The watcher, store and dialog were absent from that frame.

`pnpm check:ratchets` passed on the original stack and failed on `212276a460` only for `host-core-src-lines` (88,199 against 88,000). The base and candidate have the identical `crates/goat2-host-core/src` tree `6a65ff73da809a546b8d131aebdce89ce3c870f9`. The ratchet scripts and ceiling also match. Running `measurePartHotW4` on those inputs counted the same 88,199 production lines across 287 files. This web change leaves that pre-existing Rust overage unresolved.

## December 26 design follow-up

At `ceb20a0bee`, a 168 px sidebar left 28 px of editable width beside Clear. In the Chromium fixture, “검색어” needed 33.7 px and the last syllable was clipped. The revised minimum layout leaves 40 px, keeps all three touch targets 44 px tall and stays fixed as search gains focus. The computer mark sits 3 px closer to the icon on each axis. A leading neutral dot and 8 px of top padding distinguish the offline notice from the last partially visible row.

The focused BotSidebar, AppConnectionsDialog and deferredSurface Vitest run passed 54 tests. The five browser suites above passed 34 tests, including the stronger minimum-width assertion. Five additional Chromium checks passed in English light and Korean dark and on touch. A simulated expired connector drove the real deferred watcher. The grid showed one 7 px attention dot, which disappeared when the connector recovered. Both “Revi” and “검색어” fit beside Clear without horizontal scrolling.

NOT RUN: full repository checks and opt-in CI for this CSS and test follow-up.

## Shared button styles in production

On `af1b812314`, Chromium against `vite preview` after `pnpm --filter @goat2/web build` showed browser-default 2 px outset borders and no corner radius on Clear search, Not now, Pin and Undo. The shared CSS was loaded but scoped to descendants of `[data-v1]`. The affected buttons sat outside that scope in `apps/web/src/bot-home/BotSidebar.tsx:148–167,223–225`.

Applied the existing V1Boundary only to the affected actions. Two regression assertions failed on the parent before the fix. The focused BotSidebar, MainSurfacesPolish, BotSidebarPinnedWidth and BotSidebarSignals Vitest run then passed all 44 tests. Rebuilt and checked all four controls in English light and Korean dark against the same buttons inside the shared style scope. Clear search measured 28 px high with a 10 px radius, and the pin actions measured 24 px high with a 6 px radius. Both pin offers fit at 168 px.

NOT RUN: full suite and opt-in CI for this scoped styling fix.
