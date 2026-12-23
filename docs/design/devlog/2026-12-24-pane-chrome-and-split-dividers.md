# Pane chrome and split dividers

## Goal
The bot home's split, the Threads multiplexer and the Terminals workspace use the same bars, buttons, divider and pane
shortcuts, and the pane in use is clear at a glance.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `3c7479401ee` (2026-12-24).

- Observed: the bot home's split drew two headers (a width row and a title row, 75px together) beside a 36px tab bar, closed
  with a text "×", and its panel button stayed grey whether or not the panel was open.
- Observed: three dividers had three drag implementations. The multiplexer and Terminals wrote the store on every pointer
  move. None could be cancelled, and two had no keyboard support.
- Observed: pane headers measured 29px and the Terminals tab bar 37px, because their border sat outside the height.
- Observed: a multiplexer pane offered only Close. Its focus was a text color.

## Decisions
- (origin) Bars are 40 / 36 / 28px, buttons 28 / 24 / 20px with 16 / 14 / 12px icons, all from `--chrome-*` tokens in
  `apps/web/src/app.css`.
- (lane) `apps/web/src/split/SplitDivider.tsx` is the one divider. A drag draws at most once per frame and saves once.
- (lane) The 55ms hover delay stays on the sidebar seam only. DESIGN.md, DECISIONS.md and the design-system reference say so.
- (lane) SplitThreadLayout owns `[data-split-thread-pane]`, header included, so find, the model picker and the next-request
  shortcut still see the header as part of the split thread.
- (lane) A thread shows in one pane, so splitting a chat pane opens a terminal of that thread there. Cmd+D stays the diff in
  a chat.
- (lane) After a focus or swap chord the keyboard goes to the destination pane on the next frame. A composer that waits for a
  decision takes no focus, so another control of that side does.
- (lane) The unused TopActions board part is removed from `scripts/paper-parts.py` and its overlay. `BotTopActions`
  replaces it with real buttons.

- (review) On a touch screen a button reaches the height of its bar and half of the gap on each side: 32x40px in the top bar,
  26x28px in a pane header. 44px areas were built first and covered the next button, so a tap on More closed the pane. A
  Close button that is not drawn takes no taps.

## Bundle ceiling
On goat2 at 5c364f6c00 the first frame of "bots" is 2,587,105 B gzip and "bots with a worker panel" 2,597,816 B. With this
change they are 2,591,610 B and 2,602,131 B, 1,610 B and 1,131 B over their ceilings. The added 4.5 KB is the divider, which
the docked panel shows in the first frame, and the split's header, which works while the split thread's own chunk loads or
fails, so neither can load later. The two ceilings go up by 3,000 B (0.12%) and 2,000 B (0.08%). The other ceilings stay.

## Open Points
- Cmd+Shift+= evens the panes, and it is also a hidden zoom-in accelerator of the desktop menu
  (`apps/desktop/src/window/DesktopApplicationMenu.ts:158`). The multiplexer already used the chord before this change.
  Which one wins in the packaged app is not checked. The divider's double-click and Enter, the pane menu and the Terminals
  button do the same.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/mux-split-ui-consistency-and-craft` | Pane chrome lane | Web, client core helper, docs | see the PR (2026-12-24) |

## Verification Proofs
- Plan audit by an independent reviewer: no P0, three P1 (keyboard focus after a move, the split marker, the zoom chord). The
  first two are fixed with tests, the third is the open point above.
- `e2e/pane-chrome.spec.ts` found two defects while this was built, both fixed: the 29px header, and the pane menu's Rename
  losing its field to the menu's focus return.
- `playwright test pane-chrome split-view --repeat-each=6`: 30 passed.
- Before and after screenshots in light and dark are in the PR.
- Final review by an independent reviewer: no P0, one P1 (the touch areas above). Fixed with a touch test that fails on the old
  rule. Its two P2 (the keyboard stayed behind when the destination pane was offline, a spec that looked for a button) and its
  P3 are fixed too.
- Second round on the fixes: pass, no P0 or P1. Its three P3 (a dead spot on inactive terminal tabs and a hidden Dissolve on
  touch, two moves in one frame) are fixed after that round with tests for the first and the last.
- NOT RUN: the packaged desktop app, a physical touch device, a live offline machine.
