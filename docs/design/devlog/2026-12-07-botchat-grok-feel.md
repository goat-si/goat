# Bot chat: Grok feel (lane BC, goat-si/goat#4266)

## Goal
The Bot chat (web/desktop and phone, light and dark) feels like the Grok Bot chat the owner uses as reference: no
Steer chip on follow-ups, Grok's vertical rhythm, a short conversation anchored at the bottom above the composer, and
user and bot bubbles that read as distinct neutral shapes on the pure-black OLED canvas.

## Baseline & Audit Evidence
- Baseline: origin/goat2 `53999655ae` (2026-12-07).
- Reported (owner, 2026-12-07, screenshot of the desktop Bot chat in dark): every follow-up user bubble carries a
  "Steer" chip; 40-90px between consecutive bubbles; a wide empty band between the last bubble / Read line, the
  Thinking row and the composer; user bubble `#101012`, bot bubble `#0A0A0B` and canvas `#020203` are nearly the same.
- Observed (Grok reference screenshot at 2x, pixel scan): canvas `#121212`; user bubble `#3C3C3C` (1.7:1); bot bubble
  `#1F1F1F` with a 1px `#272727` edge; 4px between bubbles of one speaker, 16px between speakers.
- Observed (Chromium, real `BotChat` in the browser test harness, before): same-speaker gap 59.75px; every user row
  reserved a 24px hover-only meta line plus 16px row padding; a mid-run answer reserved a 34px hover-only action band;
  a short chat started at the top; user bubble vs canvas 1.09:1 (dark), 1.10:1 (light).
- Inferred from code: the phone Bot chat (`apps/mobile/src/features/goat-bot/`) already uses a 16px / 4px row gap
  (`goatBotRowGap`), `alignItemsAtEnd` and shows no Steer chip; its default dark palette is Grok's (`#3C3C3C` user,
  `#222222` bot) on `#181818`, so the phone needs at most the bot bubble's edge.

## Decisions
- Steer chip: hidden only inside the Bot chat timeline (`botChatPolish.css`); coding threads keep v1's marker. No change
  to the lifted `TimelineUserMessageRow.tsx`.
- Rhythm: `BotTimelineOverlay` stamps `data-bot-gap` (start / tight / speaker) on message rows in on-screen order (the
  list reuses row containers); CSS turns it into 4px / 16px and drops v1's row paddings in the Bot chat. v1's user hover
  meta line moves beside the bubble's foot (CSS grid, dense flow); a mid-run answer's Reply / Copy float on hover; a
  finished answer's copy / Reply / time line stays shown and tucked 2px under the bubble.
- Read line: "Read · time" ends at the bubble's right edge; the hover buttons on that line sit before it (owner,
  2026-12-07, after the first after-screenshot showed the receipt pushed in from the edge).
- Bottom anchor: an optional `alignItemsAtEnd` prop on the lifted `MessagesTimeline.tsx` (recorded adaptation in
  `scripts/v1-lift.d/timeline.txt` and `timeline_render.txt`, `docs/PROVENANCE.md`), set by `V1ThreadTimeline` for the
  Bot chat only.
- Colours: new tokens `--goat2-bot-bubble-user`, `--goat2-bot-bubble-bot`, `--goat2-bot-bubble-bot-border` in
  `apps/web/src/app.css` (light, dark, high contrast); neutral only.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_botchat_grok_feel` | lane BC | web Bot chat: Steer chip, rhythm, bottom anchor, colours | (pending) |

## Verification Proofs
- `apps/web/src/bot-home/BotChatGrokRhythm.browser.test.tsx` (Chromium): 6 pass on the change; on the baseline
  sources 5 fail (visible Steer marker; 59.75px tight gap; first bubble at the top; 1.09:1 and 1.10:1 contrast). The long
  conversation case passes on both (regression guard).
- `apps/web/src/bot-home/BotReadReceipt.browser.test.tsx`: receipt ends within 8px of the bubble's right edge, buttons
  before it (expectation changed per the owner's report above).
- `python3 scripts/v1-lift.py --check`: 0 problems.
- Design lint (`ui-lint.mjs`, static) on `botChatPolish.css`: exit 0.

## Open Gaps
- Phone: optional bot bubble edge to match Grok; phone screenshots need the shared simulator.
