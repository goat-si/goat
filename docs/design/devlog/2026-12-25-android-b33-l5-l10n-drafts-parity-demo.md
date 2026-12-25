# Android Beta .33: translations, bot chat drafts, parity fixes and the demo

Branch base: `origin/goat2` `039284051d`. Branch: `goat2_android_b33_l5_l10n_drafts_p2_and_demo_mode`. Scope: `apps/mobile-android`.

## Goal

- The request cards, the model picker and the TalkBack labels speak the phone's language in all nine languages.
- Unsent words of a bot chat stay in that chat.
- Four small differences from iOS are gone.
- Someone without a computer, such as a Play Store reviewer, can look around the app.

## Decisions

1. New words are in `values*/strings_b33_l5.xml` (105 keys, nine languages). Sentences that the app's copy tables already
   translate keep using them. `DecisionNotices.kt` is untouched.
2. Handoffs and secret requests that arrive without a title get a stand-in from the parser. The card translates exactly those
   stand-ins. Any other title is the agent's own and stays as written.
3. Bot drafts use the existing `ThreadDraftStore`, keyed by computer, bot and chat tab (the thread id when a chat has no tab).
   Text and recipient survive a restart. Attached files stay with their chat only while the app runs.
4. When the open chat changes while a message waits to be sent, nothing is sent, as before. The words now wait in the chat they
   were written in. Until now they stayed in the box and so appeared in the other chat. `Beta27BotRecipientSendTest` follows this.
   Other writers follow the same rule. The text of a link waits until the chat it opens is on screen and joins that chat's draft.
   If that chat does not open, the text goes to the chat that is shown. A waiting message that is taken back returns to its own chat.
   Once the outbox holds a message, its saved draft is gone, so a restart does not offer it again.
5. The Library names the memory folder that the computer reports, with "~" for the home folder. Before a computer has said it, the
   page says `Memory` and names no folder.
6. While `GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is false, a Google app that nobody uses is marked as not listed.
   It stays in the projection, because the connectors page reads its rules from there. Apps in use, set up but out of reach, or with
   an open request are listed.
7. The demo is drawn in place of the app by `DemoModeHost`. Its state is a `ViewModel` in memory. It has no client, no file and no
   network, and a test reads its imports to keep it so. Opening a link or a share leaves the demo.
8. The demo is offered only on the first-connection page, below the ways to connect, and not while a sign-in or a connection
   runs. The `Get GOAT for your computer` action named in the brief is not on this base. `Explore demo` stands below the pairing
   notes and does not depend on it.

## Files outside the lane's list

`LiveGoatCoreClientFrames.kt`, `GoatMemoryClient.kt` and `LiveLibraryAndMemoryClients.kt` carry `memoryRootPath` to the Library.
`PairingRouteScreen.kt` places the demo action and counts running account calls. The bot chat composer files pass the draft key.
`ThreadUiState.kt` stores the recipient of a bot draft beside its text. `LiveGoatCoreClientRuntime.kt` tells the draft when the outbox
holds the message, so `LiveGoatBotOutbox.kt` stays untouched.

## Verification

Gradle ran on JDK 21 with `--max-workers=2` and 6 GB heaps. The final run used 3 GB heaps, `--no-daemon` and a lock shared with the other
lanes, because parallel runs had been killed for lack of memory.

- Regression check: with the old production files or the old behaviour put back, 20 tests of `Beta33*` and `GoogleReleaseGateTest`
  fail. With each draft fix of the review undone, its own test of `Beta33BotDraftTest` fails (8 tests). The four tests
  added after review round 2 fail on `ea327ae4eb`.
- `check-native-mobile-ratchets --android`: all pass. `check-discipline`: 0 findings. Longest changed file: 799 lines.
- Headless renders of the pairing page and the demo looked at in Light and Dark, and in Korean.
- `:app:testPreviewDebugUnitTest` at `26a4406320`: 5,457 tests, 24 skipped, 1 failed (the JDK 21 failure under Open).
- Independent review by reading the code and by probes of the draft code. Round 1 found one P1 (a link's prompt in the wrong bot chat)
  and seven P2. Round 2 found one P1 in the fix (the recipient was lost while typing) and two P2. All are fixed. Round 3 at
  `26a4406320`: PASS, 0 P0, 0 P1, 0 P2, 3 P3.

## Not run

- NOT RUN: Gradle on JDK 17 (absent on this machine).
- NOT RUN: the other two Gradle variants, a release build, and any emulator or phone, TalkBack included.
- NOT RUN: a review of the translations by native speakers.

## Open

- `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails on this machine with and without this change: JDK 21 writes a narrow
  space before "AM".
- `LiveTF3AndroidGoatBotParityTest` (picture decode), `Beta25ActiveTurnReentryTest.r19`, `Beta22BotsAndNotesTest.ia101` and
  `Beta21NewTaskScreensTest.p155` each failed once in an earlier run on the loaded machine. All pass in the final run.
- Rare: a sent bot message can be offered again when its chat gets its tab while the message waits for its turn and another chat is
  opened before the send returns. Fix: resolve the key with `newestKey` when the send starts and when it ends.
- Files attached to an unsent bot message stay in memory after their computer is removed, until the app closes.
- When another device closed the chat on screen, the first tab counts as open, so a tap on it does nothing. That was so before.
