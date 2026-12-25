# Android Beta .33: translations, bot chat drafts, parity fixes and the demo

Branch base: `origin/goat2` `039284051d`. Branch: `goat2_android_b33_l5_l10n_drafts_p2_and_demo_mode`. Scope: `apps/mobile-android`.

## Goal

- The request cards, the model picker and the TalkBack labels speak the phone's language in all nine languages.
- Unsent words of a bot chat stay in that chat.
- Four small differences from iOS are gone.
- Someone without a computer, such as a Play Store reviewer, can look around the app.

## Decisions

1. New words are in `values*/strings_b33_l5.xml` (104 keys, nine languages). Sentences that the app's copy tables already
   translate keep using them. `DecisionNotices.kt` is untouched.
2. Handoffs and secret requests that arrive without a title get a stand-in from the parser. The card translates exactly those
   stand-ins. Any other title is the agent's own and stays as written.
3. Bot drafts use the existing `ThreadDraftStore`, keyed by computer, bot and chat tab (the thread id when a chat has no tab).
   Text and recipient survive a restart. Attached files stay with their chat only while the app runs.
4. When the open chat changes while a message waits to be sent, nothing is sent, as before. The words now wait in the chat they
   were written in. Until now they stayed in the box and so appeared in the other chat. `Beta27BotRecipientSendTest` follows this.
5. The Library names the memory folder that the computer reports, with "~" for the home folder. Before a computer has said it, the
   page says `Memory` and names no folder.
6. While `GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` is false, a Google app that nobody uses is marked as not listed.
   It stays in the projection, because the connectors page reads its rules from there. Apps in use, or with an open request, are listed.
7. The demo is drawn in place of the app by `DemoModeHost`. Its state is a `ViewModel` in memory. It has no client, no file and no
   network, and a test reads its imports to keep it so. Opening a link or a share leaves the demo.
8. The demo is offered only on the first-connection page, below the ways to connect. The `Get GOAT for your computer` action named in
   the brief is not on this base. `Explore demo` goes below it once that action lands.

## Files outside the lane's list

`LiveGoatCoreClientFrames.kt`, `GoatMemoryClient.kt` and `LiveLibraryAndMemoryClients.kt` carry `memoryRootPath` to the Library.
`PairingRouteScreen.kt` places the demo action with one line. The bot chat composer files pass the draft key.

## Verification

All Gradle runs used JDK 21 with `-Pkotlin.daemon.jvmargs=-Xmx6g -Dorg.gradle.jvmargs=-Xmx6g --max-workers=2`.

- Regression check: with the old production files or the old behaviour put back, 20 tests of `Beta33*` and `GoogleReleaseGateTest` fail.
- `check-native-mobile-ratchets --android`: all pass. `check-discipline`: 0 findings. Longest changed file: 799 lines.
- Headless renders of the pairing page and the demo looked at in Light and Dark, and in Korean.
- FULL_RUN

## Not run

- NOT RUN: Gradle on JDK 17 (absent on this machine).
- NOT RUN: the other two Gradle variants, a release build, and any emulator or phone, TalkBack included.
- NOT RUN: a review of the translations by native speakers.

## Open

- `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails on this machine with and without this change: JDK 21 writes a narrow
  space before "AM".
