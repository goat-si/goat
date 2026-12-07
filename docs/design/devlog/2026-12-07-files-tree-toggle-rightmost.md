# Files header row: the tree toggle is the rightmost control

## Goal
In the Files surface header row the tree show/hide toggle (PanelRightIcon, `data-files-tree-toggle`, Mod+\\) is
always the rightmost control: at the right end of the tree's header (after refresh, Search files,
collapse/expand-all and the keyboard help) while the tree is open, at the right end of the file header while it is
hidden (owner request, 2026-12-07, relayed by the coordinator).

## Baseline & Audit Evidence
- Baseline `origin/goat2` 2f5a80f6e1. Observed: `apps/web/src/v1/seam/goat2/files/V1FilesSurface.tsx` rendered the
  toggle only at the end of the file header, so with the tree open it sat left of the tree's header controls.
- `apps/web/src/v1/components/files/FileBrowserPanel.tsx` is a recorded v1 adaptation (`scripts/v1-lift.d/files.txt`).

## Decisions
- The coordinator first relayed this as "collapse/expand-all rightmost"; the owner corrected it to the tree toggle.
  The first commit on the branch moved FileShortcutsHelp before collapse/expand-all; the second commit restores that
  order and implements the toggle rule. Collapse/expand-all stays where origin/goat2 has it.
- FileBrowserPanel gets an optional `headerTrailing` node rendered after FileShortcutsHelp (smallest change to the
  lift); V1FilesSurface owns the one toggle and places it there or in the file header. One toggle in the DOM at a time,
  same label, attribute and shortcut. Toggling moves the button, so when it had focus, focus moves to it in its new place.
- Known cost: the tree stays 216px wide, so the Search files placeholder shows "Search file" with the extra button.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_files_collapse_right | lane FC | tree toggle placement + tests (PR #4235) | see the PR (2026-12-07) |

## Verification Proofs
- `V1FilesSurface.browser.test.tsx` "puts the tree toggle at the right end of the Files header row, after the
  keyboard help, open or hidden": fails on 2f5a80f6e1 (with the tree open the last control is not the toggle), passes after.
- "keeps focus on the tree toggle when it hides or shows the tree, by click or Mod+\\": passes after; fails with the
  refocus call removed. Whole file: 21/21 in Chromium.
- `python3 scripts/v1-lift.py --check`, `pnpm -r typecheck`, `pnpm check:ratchets`: see the PR description.
- NOT RUN: full CI lanes (manual batch only); a packaged-app visual check (screenshots come from the Chromium test render).

## Open Gaps
None.
