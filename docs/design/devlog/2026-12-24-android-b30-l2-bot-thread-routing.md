# Android: a bot's own chat opens as Bot Chat

## Goal
On Android, tapping a thread that is a bot's own chat opens Bot Chat on that chat. This holds for every place that opens a thread. A
thread a bot only started, and a side chat, still open as threads.

## Baseline & Audit Evidence
Baseline `goat2` 6128ad6197 (2026-12-24). Branch `goat2_android_b30_l2_bot_thread_routing`.

- Reported by the owner on Build 30 (2026-12-24): tapping a bot's thread opens the thread screen.
- Read in code: about 35 places open a thread by id. All of them go through `navigate`, `push`, `replace` or `selectDetail` of
  `GoatNavigator`. None asked whether the thread is a bot's own chat.
- Reported by the iOS lane and confirmed in code: a "Sent to GOAT" card names the computer by its Pen node id, while the phone keys its
  computers by the id from pairing. `CrossThreadBots.placeOf`, `resolveTurnThreadCardPresentation` and `ThreadDeliverySourceResolver`
  compared only with the pairing id, so the card found no bot and opened the thread.
- Read in code: a worker's card can carry the `botId` of the bot that started it, so `botId` alone does not make a thread a bot's chat.
- Read in code: `threadLinkOpener` opened the first computer it found when several had the same thread id.

## Decisions
- One rule in `navigation/BotThreadRoutes.kt` says which bot's chat a thread is: the bot's session, one of its open chat tabs, or a bot
  card without a parent, which is a tab the bot's list does not have yet. It looks only at bots of the computer the thread is on.
  `CrossThreadBots` shares the lookup.
- A channel's conversation (for example Slack) and a closed tab stay threads, because Bot Chat cannot show them. The lane brief asked for
  Bot Chat for every card with a `botId`. Review showed that this opened another chat and left the conversation unreadable. The host
  creates a channel's conversation with the bot's session as its parent, and sessions and tabs without one, so the two can be told apart.
- `GoatNavigator` applies the rule in its four methods, so a new caller cannot miss it. The lookup lives in `GoatNavigationState`,
  because two screens build a second navigator over the same stack.
- From a list, a notification or a link from outside, the chat becomes the only page and the Bots tab is selected. From inside a page
  it opens over that page. If the bot is already on top nothing is added, and if it is directly below, that page is returned to.
- Links in messages and history hits used `selectDetail`, which drops the page they are on. For a bot's chat they now open over it. For
  other threads nothing changes.
- The chat that was asked for stays on screen until a list of the bot's chats from after the tap says whether it is open
  (`LiveGoatBotChatChoice`). A remote Hub's list on the phone can be older than a new tab. A message always goes to the chat on screen.
- `goat2://bot` names no computer, so that page never counts as the chat of a certain computer's GOAT.
- An id that several computers have, without one named, opens nothing.
- `HostConnectionSummary.nodeIds` holds the other ids of a computer. `isMachine` is the one check for them.
- A link that starts the app opens its thread before any bot is known. The page changes to the bot's chat when the bot arrives, unless
  the person has moved on.
- When a computer is away its bots are not listed. Then a parentless card the computer marked as a bot session is enough.
- A link's prompt goes into the bot's message box beside what is there. A search hit's message is looked up in the bot's chat.

## Verification Proofs
- Red first, before the implementation: 21 of 27 new tests failed. The other 6 covered threads that must stay threads.
- The first full run at 20a158c15a's code had one failure, `Beta21BotsFullParityTest.p117`, at a load average above 45. The class passed on
  its own, and the test passed in all three later full runs.
- Review round 1 of 20a158c15a (independent, Opus 5.6 at high): no P0, two P1. A remote Hub's older list dropped the chat that was asked
  for, and a channel's conversation opened another chat. New tests for both, and for two P2, failed first. Fixed in 81c2deff6c.
- Review round 2 of 81c2deff6c: approved, no P0 or P1. One of its P2, a covered bot screen taking the request of the new one, also failed
  in a test first and is fixed in 33db59108d. That last fix has not been reviewed.
- Full `:app:testPreviewDebugUnitTest` with its Compose task on JDK 17 at 33db59108d: 5963 tests, 0 failures, 23 skipped. The 31 new
  tests are `BotThreadRoutingTest` (22) and `BotThreadRoutingLiveTest` (9), which runs the app shell against a fake computer.
- `check-native-mobile-ratchets --android` passes and `check-discipline` has 0 findings.
- NOT RUN: emulator or device, a live host, a real notification, a tablet's two columns, and the screenshots a pull request needs. No test
  covers the prompt of a pull request link that opens a bot's chat, or the shell's own callback with an id on two computers.

## Open Gaps
- A closed tab still opens Bot Chat on another chat when the phone does not know that it was closed. A remote Hub leaves closed tabs out
  of its list, and a computer that is away has no list. Next step: open the thread when a fresh list rejects the chat.
- Older than this lane: closing a tab in the background selects the closed tab, because the host's answer names it
  (`LiveGoatBotFullService.switchChatTab`). Next step: use the returned id only for `open` and `reopen`.
- If a link opens a thread and its bot arrives late, the page changes to Bot Chat while the person may be typing. The text stays in the
  thread's draft and is not carried over.
- With bots shared by several computers, a bot's old session on a computer that no longer owns it still opens as a thread.
- After a cold start, the thread page is visible for a moment before the bot's chat replaces it.
