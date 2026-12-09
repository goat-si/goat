# PR list row hover: no backdrop-filter on the actions pill

## Goal
Stop the Pull Requests list from flashing whole rows blank white on hover in the macOS Electron app.

## Baseline & Audit Evidence
Baseline `origin/goat2` f218e68581 (2026-12-09).
- Observed (owner's macOS screen recording, frame by frame): hovering rows in `V1PullRequestsScreen` blanked one
  compositor raster tile across several rows for 1-2 frames, slicing glyphs at the tile edge; only the row actions
  pill stayed visible.
- Inferred from code: `apps/web/src/v1/seam/goat2/forge/V1PullRequestsRow.tsx` `data-pulls-row-actions` switched
  `backdrop-blur-xs` on and off with every hover (P4-E #4701 made the blur hover-only) and faded opacity over 90 ms.
  Each hover added and dropped a backdrop-filter layer over the scroll area, which forces Chromium to re-raster the
  tile under it.
- Searched the forge seam, `apps/web/src/pulls/`, `V1IssuesScreen.tsx` and `apps/web/src/v1/components/pullRequest/`:
  no other backdrop-blur or will-change on list rows. The row's own 90 ms background transition paints in place and
  stays.

## Decisions
- Opaque `bg-background` pill with border and `shadow-xs`, no backdrop-filter, no opacity transition: the show and
  hide are instant, so no animated layer is created either. Opacity (not `invisible`) keeps the buttons focusable;
  `focus-within` still shows them.

## Verification
Head of `goat2_fix_pr_list_hover_tile_flicker` on 2026-12-09, Linux:
- New `apps/web/src/v1/seam/goat2/forge/V1PullRequestsRow.browser.test.tsx` (Chromium): computed
  `backdrop-filter: none`, `will-change: auto`, 0s transitions and an opaque background at rest, on hover and on
  focus. Fails on the old row (`expected 'blur(4px)' to be 'none'`), passes now.
- `pnpm --filter @goat2/web typecheck` exit 0; forge unit tests 52/52; browser tests (row, PullsScreen, PullsSearch,
  popupPolish) 11/11; `pnpm check:ratchets` exit 0; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: the macOS Electron app itself (this lane machine is Linux); the fix removes the layer the recording points
  to, and the owner's next Dev build confirms it on macOS.

## Review
One read-only review (codex, xai/grok-4.7): no P0/P1. P2: the plain opacity 0/1 toggle may still cross Chromium's
opacity compositing threshold; kept, since `invisible` would drop keyboard focus. If macOS still flashes, reveal the
pill with background, border and color only. P3 fixed: the test's alpha probe now fails closed on an unparsed color.
