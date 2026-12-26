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
- Bubbles of one group stand 6px apart with tighter corners where they meet. An answer whose actions lie under it (table, code, visual, or a
  pane up to 520px) keeps the 24px of #7390, because the actions stand in that gap.
- The unread divider keeps its 24px.
- The fade over a folded answer uses the bubble's fill. The hover fill of Show more is one step darker, because the old one equals the
  bubble in light.
- The loading shape draws an outline around the answer's lines, so the text does not move when the chat arrives.
