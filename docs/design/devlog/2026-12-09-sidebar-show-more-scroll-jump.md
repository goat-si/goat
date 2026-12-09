# Sidebar "+N more" scroll jump

## Goal
Clicking a launch group's `+N more` (or its toggle) in the Threads sidebar leaves the view where it was: the rows
above the click stay on screen and the revealed children open below them. Before, the virtualized sidebar sometimes
jumped to the bottom of all newly shown children.

## Baseline & Audit Evidence
- Baseline `origin/goat2` at `e06e72586f` (2026-12-09).
- Reported (user, with screenshot): a Priority parent with 5 children and `+283 more`; clicking it sometimes kept the
  view and sometimes jumped to just above the next thread.
- Observed (Chromium, new browser test, before the fix): with the parent's top scrolled above the viewport,
  `+283 more` moved scrollTop by 17,378px; reopening a group in the same position moved it by 327px. At scrollTop 0
  and in the plain (non-virtualized) list nothing moved.
- Inferred from reading `@legendapp/list` 3.3.5 `react.mjs`: size-based maintainVisibleContentPosition (on by
  default, `{data:false,size:true}`) anchors on `firstFullyOnScreenIndex` (`getIdsInVisibleRange`), so once the
  parent's top is out of view it anchors on the next thread below the group and adds the parent's growth to scrollTop.
  The parent and all its children are one LegendList item.
- Observed: adding `overflow-anchor:none` to the list changed nothing (still 17,378 / 327px); turning
  maintainVisibleContentPosition off fixed all cases. Focus and unmounting the button are not involved (the plain list
  and Enter activation behave the same as a click).

## Decisions
- Hold maintainVisibleContentPosition off only while a click on a launch group control
  (`data-launch-group-control`) is being laid out, released 120ms after the last item size change or 400ms after the
  click. Keeping it on otherwise preserves compensation for rows measured while scrolling up and for
  `scrollIndexIntoView`. Flattening children into separate LegendList items would also fix it and virtualize large
  groups, but is a larger change.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_sidebar_show_more_scroll_jump` | sidebar scroll-jump lane | fix + browser test | see READY report (2026-12-09) |

## Verification Proofs
- `apps/web/src/v1/seam/goat2/sidebar/launchGroupShowMoreScroll.browser.test.tsx`: 3 failed / 4 passed on the
  baseline sources, 7/7 passed with the fix (4 runs).
- Sidebar unit tests (`vitest --project unit src/v1/seam/goat2/sidebar/`): 216 passed. Sidebar browser tests: 12
  passed. Sidebar browser-perf test: 1 passed.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`:
  exit 0.
- NOT RUN: full web unit and browser suites, desktop packaged-app check.

## Open Gaps
- A size change that does not come from a click (a live update growing a parent whose top is above the viewport) still
  goes through LegendList's anchor choice. Next step if it shows up: render launch children as their own list items.
