# Web Bot chat read receipt placement and time

## Goal
Under the latest user bubble the bot has read, the web Bot chat shows "Read · 3:12 AM" (localized, e.g.
"읽음 · 오전 3:12") directly under the bubble's bottom-right edge, as the mobile Bot chat does.

## Baseline & Audit Evidence
- Baseline `13216bdf7a9` (goat2, 2026-12-07).
- Reported (owner screenshot, 2026-12-07): "Read" sat about a bubble-height below the latest read user bubble, with no time.
- Observed: `apps/web/src/bot-home/BotTimelineOverlay.tsx` appended the receipt slot as the last child of the v1
  user row body, below v1's hover row (time, revert, copy) from `apps/web/src/v1/components/chat/TimelineUserMessageRow.tsx`.
  That row is `opacity-0` but keeps its height, so the receipt landed 32 px below the bubble in Chromium.
- Observed: the mobile Bot chat formats the receipt as `Read · <time>` (`apps/mobile/src/features/goat-bot/GoatBotMessageParts.tsx`, `goatBotTime`).

## Decisions
- Put the receipt slot right after the bubble (the body child holding the sr-only author `h3`); v1's hover row stays below it.
- The time is the send time of that message from the thread log (`input.accepted` or the user `item.completed` line),
  formatted with the web locale (`Intl.DateTimeFormat(locale, { hour, minute })`). A message known only from a checkpoint
  has no send time in the log, so its receipt reads "Read" alone.
- New catalog key `botHome.readReceiptAt` ("Read · {time}") in all nine web locales.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_web_bot_read_receipt_time | web bot read receipt lane | web Bot chat receipt | see landing commit (2026-12-07) |

## Verification Proofs
- `apps/web/src/bot-home/BotReadReceipt.browser.test.tsx` (vitest browser, Chromium): failed first on the baseline with
  "expected 32 to be less than or equal to 6" (receipt top minus bubble bottom), passes after the fix with the receipt
  under the bubble, right-aligned within 8 px, reading `Read · <time>`.
- `vitest run --project unit` on `BotGrokUx.test.tsx`, `botChatText.test.ts`, `BotChatPolish.test.tsx`, `i18n/catalogs.test.ts`: 42 passed.
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0, all PASS.
- NOT RUN: full web unit and browser suites (owner's daily machine; only touched files ran).

## Open Gaps
- The receipt time follows the web locale's clock style; it does not read the v1 timestamp setting (12/24-hour), which the overlay cannot see.

