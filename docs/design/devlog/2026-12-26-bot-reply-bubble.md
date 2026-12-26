# Bot chat: the bot's reply has a bubble again on web and desktop

Base `goat2` @ `70bf8e0db49`. Class C2 (one client, styles only).

## Cause

- The reply bubble was removed on purpose in #7282 (`2cc1817c795`, 2026-12-25). It deleted the fill, the border, the corners and the
  tokens `--goat2-bot-bubble-bot` and `--goat2-bot-bubble-bot-border`, following DESIGN.md 3.4 "NO 1". It applied to every width and both
  themes.
- iOS and Android kept their bubbles, so the clients no longer matched.
- The owner asked for the box back in the desktop app (2026-12-26).

## Decisions

- Only a bot chat changes. Coding threads keep prose on the open canvas.
- The fill is `--surface-bevel-outer` and the edge is `--goat2-card-border`. Both already follow color themes, the dark brightness setting
  and high contrast, so no token comes back.
- Bubbles of one group stand 6px apart with tighter corners where they meet, whatever they hold and at every pane width (see below).
- The unread divider keeps its 24px.
- The fade over a folded answer uses the bubble's fill. The hover fill of Show more is one step darker, because the old one equals the
  bubble in light.
- The loading shape draws an outline around the answer's lines, so the text does not move when the chat arrives.

## Follow-up: no exception inside a group

Base `goat2` @ `3f3d868795f`.

- The first version kept 24px under an answer with a table, code or a visual and in a pane up to 520px, because #7390 put its actions in
  that gap. The owner asked for the bubbles to stand together, so the exception is gone.
- Copy, Reply and the time lie once, under the last bubble of a group, at every width.
- A bubble before the last one has a single menu button at its right. It is out of the flow, so it takes no height. Every answer leaves
  32px free there, so the button never lies over words and text does not wrap again when the next answer arrives. It shows on hover,
  keyboard focus and while its menu is open. A touch pointer cannot hover, so there it always shows. The menu has Copy, Reply and the
  time, like the message menu of the phone apps.
- Group boundaries, the 28px between speakers and the unread divider are unchanged.

### Review fixes

- Dismissing the unread divider joins two groups by changing only `data-bot-group`. The overlay watched added and removed elements, so the
  reply above the divider kept the full action row. It now watches that attribute too.
- The menu button's grid area ended at the bottom of the answer, over a file under the bubble. It now ends with the bubble's row.
- A long file name widened the grid. The second column is now only the room that is left, so a file takes no width from the bubble and is
  cut inside the lane.
- An answer with only a file has no words to copy or quote, so it has no actions. That was so before.
