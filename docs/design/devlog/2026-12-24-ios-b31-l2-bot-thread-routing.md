# iOS: a bot's own conversation opens in Bot Chat

## Goal

Reported by the owner on 2026-12-24 with Build 30 on an iPhone: tapping a bot's thread opened the coding thread page, also from the
"Sent to GOAT" card in a thread. A bot's own conversation must open in Bot Chat from every place, as on the desktop
(`apps/web/src/notifications/openThreadPatch.ts`). Work a bot started stays a thread.

## Baseline

`goat2` at `6128ad61972710cff5647283a5e171071b86bc66`.

## Cause

Read from the code at the baseline:

1. No path that opens a thread asked whether it is a bot's conversation.
2. The card did have a branch for it, which never ran. It needs `WorkspaceViewModel` from the SwiftUI environment, and the app never puts it
   there, so the card showed the name the host recorded and opened the thread.
3. With the workspace in the environment the lookup could still miss, because a host names a computer by its Pen node ID and the roster uses
   the phone's own ID.

## What changed

- `Navigation/BotThreadRouting.swift` decides what a thread is. A bot's session thread or open chat tab counts, on the computer the ID
  names. So does a card marked as a bot's own (`kind == "bot"`), by its `botId`. Parent, launcher and kind of work are never read.
- `GoatNavigator` asks it in `navigate`, `selectDetail`, `openThreadPreservingBotOrigin` and `openLinkedThread`. Every caller passes one of these.
- Four places that write the stack themselves ask it too: the Threads tab reopening its last thread on iPad, Back to main thread of a side
  chat, Return to chat of a file, and the bot card.
- An ID on several computers opens nothing and shows the existing alert, unless the caller names the computer.
- The chat tab that was asked for is selected (`Navigation/BotChatTabSelectionStore.swift`, `Features/Bots/Chat/GoatBotRequestedChat.swift`).
  Unsent text and attachments of the chat that was left come back with it. A tab newer than the open screen is looked up once.
  The tab stays chosen when the bot's list arrives later, until the person picks another chat.
- A link with a prompt to a bot's thread fills the message box of Bot Chat and shows the notices of the thread page.

## Entry points

| Entry | Goes through |
|---|---|
| Threads list, search, groups, board sheet, iPad thread keys, command palette | `WorkspaceViewModel.openThread` |
| Feed cards, child rows, `goat-thread://` links, thread search, Agents, side chat | `openLinkedThread` |
| "Sent to GOAT" card and sender row | `openBotChat`, else `openLinkedThread` |
| Inbox, Decisions, past decisions | `InboxRoutes.openThread`, `selectDetail` |
| Pull request pages | `PullRequestThreadNavigationHelper`, `navigate` |
| Deep links, universal links, notifications, quick actions, refused offline approval | `GoatNavigator.open(_:)`, `selectDetail` |
| Links in pull requests, issues, files and notes | `openThreadReference` |
| Bot home, briefing, docks, scheduled task runs | `openThreadPreservingBotOrigin` |
| Live call, terminal, review and merge back | `selectDetail` or `openLinkedThread` |
| iPad window restore | `navigate` |

## Decisions

- A secret is typed only on the page of the thread. The button on a bot's secret card opens that page (`openThreadPage`), the one exception.
- A page that is open is never replaced when the roster arrives later, because typed text would go out of sight. At a cold start a link
  from outside waits up to 2 seconds for the roster instead. The saved roster now holds the chat tabs, so this is rare.
- A Bot Chat route without a computer counts as the same chat only when one computer has such a bot.
- The main bot of the preview data had an ordinary coding thread as its conversation. It has its own ID now.

## Known limits

- A search hit or a link to a message in a bot's conversation opens the chat and does not scroll to the message.
- A secret of a bot in the Inbox takes two taps, one to the chat and one to the thread.
- A chat tab known to be closed and a channel's conversation open as a thread since the release build (`2026-12-24-ios-build31-ship.md`). A closed
  tab of a bot that several computers share still opens its bot, because a relayed roster leaves closed tabs out. A bot card without
  `botId`, from an older host or a search, opens the only bot of its computer.
- A thread's Files page opened by a link on iPad still shows the thread beside it, also for a bot.
- A chat opened without a computer (`goatBot()`, from the dock) is not recognised as already open when several computers have a main bot. A
  link then opens the named chat above it.
- Attachments added while a cold start is still running go when the screen opens its bot again, as before. The text stays.
- `WorkspaceViewModel` is still missing from the SwiftUI environment. Adding it also turns on bot mentions in the composer and bot sender
  rows, which have never run in the app.

## Verification

Observed on 2026-12-24, on a Mac, at `e4b95ebae5`:

- Red first: `Build31BotThreadRoutingTests` on the baseline had 14 of 17 tests failing. The 3 that passed are the ones that say what stays
  a thread. One assertion of the deep link test also failed because its navigator had no link scheme, which was corrected.
- `swift build --build-tests`: no warnings.
- `swift test` without the three tests that do not end on macOS (see
  [the Build 28 entry](./2026-12-24-ios-b28-l3-perf-optimization.md)): 6,712 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests
  passed. 44 of them are new, in `Build31BotThreadRoutingTests` and `Build31BotChatOpeningTests`.
- The iOS file length ratchet passes and check-discipline has 0 findings.
- `xcodebuild -scheme GoatMobileiOS` for the iOS Simulator: succeeds, no warnings. It builds the library, not the app target.
- A plan audit found 7 P1, all taken into the plan. The first review of the diff found 0 P0 and 2 P1, the second 0 P0 and 1 P1. All are fixed
  with a test each. The fix of the last one, `e4b95ebae5`, came after the second and last round and was not reviewed again.

Not from this change: `aHostWithoutTheCapabilityIsReadOnlyButListsEveryAccount` failed in 6 of 20 parallel runs and in none of 15 runs of
its suite alone. It reads the shared `ProviderAccentStore`, which another test of the same computer ID writes. Not run on the baseline.

NOT RUN: a simulator, a phone, an iPad, screenshots, a real notification, CI.
