# Translucent thread-drag overlay

## Goal
While a thread is dragged over the chat pane, the messages and the composer stay readable, and it is obvious where the
composer is and when a release will land in it. Light and dark.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `8f169bb295` (2026-12-22).

- Reported (owner, screenshot): dragging a thread over the chat turns the whole pane into a solid dark sheet.
- Observed: `.goat-mux-drop-preview` (`apps/web/src/mux/mux.css:165`) filled with `--surface-row-hover`, a solid colour in both
  themes (`apps/web/src/app.css:14,180`). The centre zone's preview is the whole pane (`mux/dropGeometry.ts`,
  `zonePreviewRect`), so it covered the composer too. Computed fill in dark: `rgb(28, 30, 35)`.
- Observed: every pointer drag shares that one preview (pinned and other sidebar rows, palette rows, pane headers,
  terminal rows). File drags never draw it, they only highlight the composer.
- Observed: beside the composer card, inside its area, the ring showed but a release did nothing. The event landed on
  the stage, whose handler only acted on splits.

## Decisions
- (owner) The overlay is translucent.
- (lane) The fill is 8% of `--fg-primary`, so it follows every palette. No `backdrop-filter`: a full-pane blur costs GPU time
  on every drag frame.
- (lane) While a split zone is previewed, each composer on the stage keeps a thin outline. The hovered composer gets a 2px
  ink ring that follows the card's own corner radius.
- (lane) A release anywhere the ring shows goes to that composer.
- (lane) Zone geometry and file drags are unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/web-thread-drag-translucent-drop-overlay` | web thread-drag lane | `apps/web/src/mux`, drag tests, this entry | see the PR head |

## Verification Proofs
On this branch (2026-12-22):

- Plan audit (independent reviewer): PASS, no P0/P1. Its two P2 notes (pass the refs through unchanged, choose the pane by
  id) are in the code and the test.
- The new test in `pinnedThreadContextDrag.test.tsx` (release beside the card) failed before the fix and passes with it.
- `vitest run --project unit` on the drag, composer, drop-wire and `src/mux` suites: 118 passed.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:frontend`: exit 0.
- Playwright `pinned-thread-context-drag` and `mux-spaces`: 16 passed.
- Browser captures before and after, light and dark: centre, right and top zones, a two-pane Space, a palette drag, a file
  drag, the composer and its margin. Margin release: 0 chips before, 1 after.

NOT RUN: full web suite, packaged desktop app, frame-rate measurement during a drag.

## Open Gaps
None known in this scope.
