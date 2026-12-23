# Android Beta .25, lane A8: bot chats stuck on Thinking

Branch `goat2_android_b25_a8_bot_thinking_hang`, based on lane A6 at 473d032957. Scope: R7, R13, R14 and R20 of the audit "leave a
running thread, come back, stuck on Working + Thinking". Lane A7 owns the same problem in `core/rpc` and `features/threads`. This lane
changes only `features/bots`, its tests and this file.

## Commits

| Commit | Content |
|---|---|
| db14ae9b6b | R7, R13, R14, R20 with `Beta25BotActiveTurnReentryTest` |
| ad54e0ff22 | Findings of the review, with seven more tests |

## Causes and fixes

- **R7, a page took back what came live.** A6 had moved the page code to `LiveGoatBotThreadPages.kt`. The chat is followed before its page
  is asked for, so the page can be older than what shows. `LiveGoatBotPageMerge.kt` keeps rows with a higher line number than the page
  and rows that still run. The page decides about runs up to its last line. When live lines went further
  (`LiveThreadCoverage.newest`), a run that ended since stays ended and one that started since stays open.
- **R13, updates were dropped during loads and changes.** The view model listens from the start of a load. While a load or change runs, an
  update moves on only the conversation (`GoatBotLiveUpdates.kt`): messages, running state, background work and history. A chat behind a
  relay is followed before `list_bots` answers, when the thread is already known.
- **R14, the chat ignored its own card.** `activeWorkSignature` now holds whether the chat's own card runs.
- **R20, a running tool without a path read as Thinking.** Any running tool is a work step. Reasoning is not a tool, as in
  `mobileBotLiveStatus.ts`.

## Decisions

- **Online state waits for the load.** The reload after a reconnect starts with the update that finds the chat offline. An update during a
  change therefore does not mark the chat online, or that reload would never start.
- **A message being sent shows once.** Its text is still in the message box, so its outbox row waits for the result of the send.
- **An empty chat waits for its page.** Before that nobody knows whether it is empty.
- **Saved rows never count as newer.** The log on the computer can have been written anew, with lower numbers.
- **A dispute is settled by asking once more.** The phone also assumes ends of runs, for example when a replay repeats a start. When an
  older page says the last run is on and the phone has an end for it, the page is read a second time. If that page has every line the
  phone had when it asked and still shows the run open, the end was assumed and the run is on. A page that is staler than that proves
  nothing, and the run stays ended. A message queue that changed under an older page is read again the same way.
- **A connection lost during a load or change** is looked at again when that is over, and the chat then loads once more.
- **A chat opened again** shows from memory at once. `observeUpdates()` therefore also reports the state it finds for an open chat.

## Found on the way

- "Load earlier" replaced the known runs with those of the older page. A page cut in the middle of a run left that run open, and Thinking
  stayed after the turn of today ended. Older pages now only complete the known runs.
- A page could ask again for an approval that was answered while the page was on its way.
- After a change of chat, `observeUpdates()` skipped the state it found, so a change in between was lost.

## Known limits

- **For the owner of `core/rpc`:** the app reaches bot chats through `CutoverGatedGoatCoreClientDelegates.goatBotFull` (line 348 at
  473d032957). It does not forward `refreshSnapshot`, `loadSavedSnapshot`, `renameChatTab`, `answerQuestionFreeform`, `markVisited`,
  `loadBotFiles` and `readBotFilePreview`, so the defaults of the interface run. Pull to refresh does not read a new page, for example.
  The tests here call the service directly.
- A tool whose end fell into a replay gap that was never filled can read as Working until its run ends.
- "Load earlier" can put an older line over a newer one with the same id. This was so before.
- R2 (the old screen ends the new screen's subscription) also affects bot chats. Its fix is in lane A7.
- Lane A7 plans live message rows in the shared thread state (R4). Bot chats already draw a `streaming-<thread>` row, so whoever merges
  both lanes should check that the text of a running reply shows once.

## Verification

- Red first: 13 of the first 20 tests failed on 473d032957 for the reported reasons. The other seven hold behaviour that must stay. The
  seven tests for the review findings all failed on db14ae9b6b.
- On ad54e0ff22, with JDK 17: `Beta25BotActiveTurnReentryTest` 27 of 27. The full `:app:testPreviewDebugUnitTest`, which includes the
  Compose tests, ran 4,093 tests with 0 failures and 13 skipped.
- `check-native-mobile-ratchets.ts --android` 0/0. `check-discipline.ts` 0 findings.
- One independent review (claude-opus-5-6, high) of db14ae9b6b found no P0 or P1 and six P2. Five P2 and two P3 are fixed. The sixth P2 is the
  wrapper above.
- NOT RUN: a review of ad54e0ff22, because a second round follows only a P0 or P1.
- NOT RUN: emulator, phone, a live host, a real reconnect. The PR needs head-tied screenshots.
- The `cxc` command is not installed on the lane machine, so this file is the record of the loop.
