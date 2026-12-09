# Bot chat timeline scroll (min-height in the chat tab column)

## Goal
A person can scroll the GOAT Bot chat timeline on Desktop and Web again, with and without the chat tab strip and the
split pane, for release `20261209.1`.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `8e9a533390` (2026-12-09).
- Reported (owner, 2026-12-09): the Bot chat timeline does not scroll on macOS Desktop and Web.
- Inferred from code at `8e9a533390`: #4568 (`324369849ad`) wraps `<BotChat>` in a column flex box
  `data-bot-chat-column` (`apps/web/src/app/Workspace.tsx:572`). `P.ChatColumn` (`apps/web/src/paper/parts.tsx:535`)
  has `overflow: clip`, which is no scroll container, and no min-height, so its automatic minimum height is its content:
  the column grows to the whole transcript and `.messages-timeline-scroll` gets no bounded height. Before #4568 the
  column was a direct child of the row `data-split-main`, where height is the cross axis and stretches.
- Observed: the new browser test failed before the fix with the timeline 4378 px tall (5098 px beside the split pane)
  in a 600 px well.

## Decisions
- `P.ChatColumn` sets `minHeight: '0px'` (only `BotChat` uses it). Every other ancestor in the chain already sets
  `min-height: 0` or is a row item; `BotChatTranscriptLayer`'s `display: contents` + `inert` wrapper does not
  block the wheel (the test scrolls with real wheel input).
- Review (Grok 4.7, read-only): no P0/P1. P3, fixed forward: `parts.tsx` is generated and
  `scripts/paper-parts.d/overlay.json` records only quoted values, so a board regeneration cannot carry the new
  property. `--overlay-from` refuses this hand edit loudly and `BotChatScroll.browser.test.tsx` fails without it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_bot_chat_scroll_min_height` | P0 fix lane | ChatColumn min-height + browser test | see PR (2026-12-09) |

## Verification Proofs
On the branch tip:
- `vitest run --project browser src/bot-home/BotChatScroll.browser.test.tsx` -> 3 failed with the fix reverted
  (`expected 4378 to be less than 600`); 4 passed with it.
- `vitest run --project browser src/bot-home/` -> 3 files, 13 tests passed.
- `vitest run --project unit src/bot-home/` -> 33 files, 267 tests passed.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

NOT RUN: full CI (`scripts/ci-full.sh`), the packaged Desktop app by hand, mobile (no `apps/mobile` change).

## Open Gaps
- P3: teach `scripts/paper-parts.py` to record added style properties, so generated parts can carry layout fixes.
