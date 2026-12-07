# Bot chat: one meta line under the latest read bubble

## Goal
Under the latest read user bubble in the web Bot chat, one meta line: "Read · 8:52 PM" beside the copy button. Other
user messages keep just their time and copy (owner report 2026-12-07, relayed by the coordinator).

## Baseline & Audit Evidence
- Baseline `origin/goat2` af9cb27d28. Observed (browser test render, hovered): "Read · 8:52 PM" right under the bubble
  and a second line "12/5 8:52 PM" + copy below it.
- Inferred from code: the receipt slot is placed after the bubble (`apps/web/src/bot-home/BotTimelineOverlay.tsx`), above
  v1's meta line in `apps/web/src/v1/components/chat/TimelineUserMessageRow.tsx`, which is hidden until hover or focus.
- Mobile (`apps/mobile/src/features/goat-bot/GoatBotMessageParts.tsx`, receipt caption): one caption, "Read · time" for
  the read message or just the time; no stacking there, nothing to change.

## Decisions
- The overlay puts the receipt in place of v1's time on v1's meta line and hides that time; the line stays visible for
  the receipt while its buttons keep v1's hover/focus reveal (bot-only CSS). A folded message without that line keeps the
  receipt right under the bubble.
- TimelineUserMessageRow (v1 lift) only gains two data attributes; hash recorded in `scripts/v1-lift.d/timeline.txt`.
- The receipt shows the time only (its existing format); v1's day-aware time and its tooltip are hidden on that one message.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_bot_read_receipt_inline | lane FC | overlay + CSS + test | see the PR (2026-12-07) |

## Verification Proofs
- `BotReadReceipt.browser.test.tsx` "shows one meta line under the latest read bubble": fails on af9cb27d28 (receipt 23px
  above the copy button), passes after. The older test now checks the receipt line sits under the bubble and ends at its edge.
- bot-home and threads unit tests, bot-home and timeline browser tests: pass. v1-lift check, typecheck, ratchets: see the PR.
- NOT RUN: full CI lanes (manual batch only); packaged-app visual check; phone simulator (mobile unchanged).

## Open Gaps
None.
