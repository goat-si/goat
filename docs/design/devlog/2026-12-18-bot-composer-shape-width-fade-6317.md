# Bot chat composer shape, Chat width and end-of-chat fade (#6317)

## Goal

In a bot chat the composer keeps one bounded shape whatever runs in the background, follows the Chat width setting
like the answers above it, and the last message stays crisp when the chat is scrolled to the very end.

- Issue: goat-si/goat#6317 (reported on the Windows desktop nightly, dark theme).
- Base: `origin/goat2` `f33db24edf`. Class C2 (web CSS and one timeline attribute; no contract, store or host change).

## Audit (inferred from code at `f33db24edf`, then reproduced in Chromium)

1. **Box vs. bare line.** `apps/web/src/lift-entry.css:198-206`: composer style `minimal` (an agent can set it with
   `appearance.theme_set` layout) cleared the composer Host (`[data-slot=composer-host]`: no fill, no border) and
   drew a 1px line under the input. `ComposerSurface.Main` (`apps/web/src/components/chat/ComposerSurface.tsx:50`)
   draws its own card only while a banner is attached (GOAT 1 parity: the card moves from Host to Main). So in
   `minimal` the composer was a box only while a status line such as "Waiting on 2 subagents" was attached.
   `docked` flipped the other way: its rule (`lift-entry.css:188`) replaced Main's ring with the bevel highlight, so
   with a banner the card had a fill and no edge, and Host's highlight showed as an arc above the banner.
2. **Chat width ignored.** `apps/web/src/composer/V1ThreadComposer.tsx:482` pinned `--chat-content-max-width:
   40.75rem` on the bot composer. It dates from `6d750f0a13` (G24), when the bot chat was a 700px column. The bot
   timeline has since followed the setting (`lift-entry.css:32-38`, `[data-chat-width]` rules at `:149-172`), so the
   composer stayed 652px under answers 640 to 1292px wide.
3. **Last message fades.** `lift-entry.css:353` draws a 40px gradient to `--background` over the bottom of every
   GOAT 2 timeline viewport (PERF-P0-04 replaced the old mask with this overlay), whatever the scroll position. At the
   end of a chat it faded the last bubble's bottom, the colour shift the issue measured.

## Fix

- `lift-entry.css`: `minimal` is now the floating card drawn flat: Host keeps its border and fill and loses only the
  lift shadow, and Main draws the same 1px ring while a banner is attached. The line under the input is gone.
  `docked` with a banner clears Host completely and draws Main's top and side edges as offset rings, so the docked
  card keeps its open bottom in both states.
- `V1ThreadComposer.tsx`: the bot composer no longer overrides `--chat-content-max-width`. It inherits the
  Chat width value like the timeline.
- `V1ThreadTimeline.tsx`: the timeline root carries `data-timeline-more-below` while its content overflows, the
  reader is away from the end and live follow is off. The fade rule needs it, so the fade hints at more conversation
  and never covers the last message at the end.

Kept: the bot composer's own gutter (`clamp(12px, 3.5cqi, 24px)`, pinned by
`apps/web/src/ui-state/shellPolish.test.tsx:677`). Below about 1250px of column, or at Chat width full, the composer
is therefore up to about 30px wider than the answers on each side. At every capped width with room it matches the
answer column exactly. Not done here: a composer style control in Settings, Appearance (the issue's suggestion 4).

## Proof

- Fail-first: `apps/web/src/bot-home/BotComposerShape6317.browser.test.tsx` (8 Chromium tests, real
  `V1ThreadComposer` with the real background-work banner, real `BotChat`). On the base: 7 failed, 1 passed
  (`floating` is the control). Failures: minimal "no box without a status line", docked "no box with a status line",
  composer 652px against answers 832, 640, 1152 and 1292px, fade drawn at the very end. With the fix: 8 passed, three
  runs in a row.
- `apps/web/src/perf/threadsScreenSurfaces.browser.test.tsx`: its demo thread fits the viewport (no content below), so
  after the fix it compared an undrawn overlay with the mask. It now asserts no fade there, turns the fade on for the
  capture, and still requires the overlay's pixels to match the old mask (worst channel difference <= 2). Passed twice.
- Visual check: before/after Bot chat captures (light, Chat width wide, `minimal`) and composer captures for the
  three styles with and without a status line in light and dark. They are attached to the PR and not stored here.
- Suites, gates and review: see the PR for the exact commands and results on the final head.
