# 2026-12-10 Mobile GOAT Bot: message actions only in the long press menu

Owner request with an iPhone screenshot: remove the Copy icon under bot replies and offer Copy only
in the long press menu, as the iOS context menu does (lifted bubble over a blurred chat, Copy /
Select text / Share). Base `origin/goat2` f75b908dc5f.

## Before

- `GoatBotBotCaption` drew a one-tap `GoatBotMessageCopyButton` beside the time under every bot
  reply with words, so a group of replies showed stray copy icons in the timeline.
- `GoatBotMessageActions` opened `ActionSheetIOS` (iOS) or an `Alert` (Android) from a
  `Pressable` long press: a bottom sheet, not the native context menu.
- Markdown replies had no message menu; their long press started native text selection.

## After

- `GoatBotMessageActions` wraps the bubble in the shared `Menu` with `shouldOpenOnLongPress`:
  `UIContextMenu` on iOS, the anchored menu on Android. Actions: Copy (`doc.on.doc`), Select text
  (`character.cursor.ibeam`, opens the existing select sheet), Share (`square.and.arrow.up`). Titles go
  through `useSafeGT` and reuse existing catalog entries in all nine locales.
- `GoatBotMessageCopyButton` and the caption's `copyText` are gone; the caption is the time only.
- Plain, Markdown, question and person bubbles all take the menu. Markdown in the chat renders
  with native selection off (`SelectableMarkdownText` `selectable`), so one long press means one
  thing; links keep their tap. Replies holding a live visual keep the page's own touches.
- Screen reader actions on grouped bubbles keep the same three actions, now translated.

## Proof

`apps/mobile/src/features/goat-bot/GoatBotMessageActions.test.tsx`: 11 of 12 RED on base (no menu,
an inline Copy, Markdown without the menu), 12 GREEN on the fix.

NOT RUN: device or Simulator check of the lifted-bubble menu over a Markdown reply.

Review (Codex gpt-6.1-terra xhigh round 1), P2s: a table card has no message menu, so its Markdown
keeps native selection (fixed: `isGoatBotTableText`). Fix forward: plain bot cards are not one
screen reader element (their links stay separate), so VoiceOver/TalkBack users lost the Copy button
route; give those cards a reachable copy action.
