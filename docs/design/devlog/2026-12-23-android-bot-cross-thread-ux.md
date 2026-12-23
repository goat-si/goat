# Android: bots and threads that write to each other

## Goal
On Android a person sees which bot or thread a message went to, who sent one, and what it said. They can also write to another bot from a
bot's chat with `@`. This matches #7146 (shared core) and #7148 (web).

## Baseline & Audit Evidence
Baseline `goat2` a6f83724d8 (2026-12-23), which includes #7139, #7146 and #7148.

- Owner feedback: a card for a thread this phone does not hold said only "Other thread" and the computer's name.
- Inferred from code: `FfiTurnThreadTarget.title` is empty when a message is sent, so the title has to come from the cards or the feed.
- Inferred from code: the recipient picked with `@` lived in the composer and was lost while the text stayed. The context for the host was kept
  in a map beside the message, keyed by chat.
- Inferred from code (`bot_address.rs`, `route_bot_target`): the host passes a message only between its own bots and refuses it otherwise.

## Decisions
- A thread's title comes from the phone's own card. If there is none, it comes from one pass over the entries already loaded in the same feed.
  No request is made for a title. The preview of the message is always shown, so a card without a title still says what was sent.
- Two computers can hold the same thread id. When both the card and the feed name a computer, the names have to match.
- A sender counts as a bot only by the sender thread the host logged. Words inside a message never make its sender a bot.
- Coordinator: an exact bot name wins. Otherwise `에게`, `한테` or `께`, each with an optional `만`, `도` or `는`, is removed from the end.
  `에게서` and `한테서` mean "from" and never address a bot. iOS uses the same rule.
- The recipient and the context records travel with their own message through upload and send. The map is gone. A message whose chat changed
  before it was sent stays in the message box.
- A file for another bot is uploaded without a thread, online and from the outbox. An uploaded file is used again only for the same thread.
- `/clear` is not offered while the text is for another bot, because it would reset this chat's bot.
- An edited waiting message keeps its bot, so `@` offers no bots during the edit.
- Difference from web: a chat on a Hub this phone is connected to directly still offers other bots, because that host owns them. Only a chat
  relayed from another computer offers none.

## Verification Proofs
- Red first: 14 of 20 new tests failed before the behaviour was added.
- Review round 1 of d3506e447c (independent, Opus 5.6 at high): no P0, two P1. A message could reach the wrong bot after a chat switch or a
  failed upload, and `/clear` could reset this chat's bot while the text was for another. Both are fixed in 2cdc898e09, with two P2 and two P3.
- The guards from that fix and the one for queued files were removed for one run. The six matching tests failed and the other 36 passed.
- Review round 2 of 2cdc898e09: approved, no P0, P1 or P2.
- Full `:app:testPreviewDebugUnitTest` on JDK 17 at 2cdc898e09: 5271 tests, 0 failures, 14 skipped. The 42 new tests are part of it.
- `check-native-mobile-ratchets` passes and `check-discipline` has 0 findings. The largest changed Kotlin file has 787 lines.
- The cards, delivery rows, recipient bar, menu and chips were rendered headless in light and dark with Korean text and looked at. That was
  before 2cdc898e09, so the recipient name on waiting messages has not been rendered.
- `scripts/disk-preflight.sh` refused the build machine because `kache` is not installed there. It had 144 GB free, and Gradle does not use
  `kache`, so the Gradle builds went ahead.
- NOT RUN: emulator or device, TalkBack, a real Korean keyboard, a live host, and the screenshot upload a pull request needs.

## Remaining Risks & Next Steps
- Find in a bot chat can match text inside a collapsed row, which stays collapsed.
- The title index is built again for each feed update while a reply streams. The parsed messages behind it are cached.
- In a relayed chat a typed `@Ops` is sent to this chat's bot as plain text, without a notice.
- No test covers the upload cache per thread, or that a recipient is ignored during an edit.
- The group headers of the bot-chat menu ("Bots", "Skills" and others) are English in every language. They were so before this change.
