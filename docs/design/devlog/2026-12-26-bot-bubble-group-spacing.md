# Bot chat: consecutive messages stay together

Base `goat2` @ `1d2d7d3f353`. Class C3 (three clients, no contract change).

## Cause

- iOS drew the ellipsis under every bubble (`GoatBotMessageActions.swift`, `placed`) and only the time followed the group position. Bubbles of
  a group also stood 8 pt apart, not the 4 pt of `GoatBotGroupPosition.rowGap`.
- Android did the same in `GoatBotMessageFooter` (48 dp for each bubble). A reply that was being written was drawn as a group of its own, so it
  moved 12 dp when it was finished.
- Web and desktop: short answers have their actions beside the text and were fine. Answers with a table, code or a visual, and every answer in a
  pane up to 520 px, reserved a row below each message.

## Decisions

- The ellipsis is under the last bubble of a group. A card or a result after that bubble has no ellipsis, so the bubble keeps it.
- A long press on words still selects them (Build 32, Beta 33). The selection menu of a bubble without an ellipsis also has "Message actions"
  with all actions of that message. A long press beside the words opens them directly. VoiceOver and TalkBack have them as custom actions. On
  Android, Enter or the Menu key opens them on a focused bubble.
- Web: inside a group the action row lies in the 24 px gap and shows on hover or keyboard focus. A touch pointer cannot hover, so there it stays
  visible in the gap.
- Group boundaries are unchanged. The grouping rule was already in each client (`goatBotFeedItems`, `GoatBotTimeline.build`,
  `withBotChatRhythm`). Moving it to `goat2-client-core` is not part of this fix.
- The person's own consecutive messages keep their menus.
