# iOS Build 32: release

## Goal

TestFlight 1.0.0 (32) of the native iOS app with nine Build 32 lanes. Each lane has its own entry, `2026-12-24-ios-b32-*.md` or
`2026-12-25-ios-b32-*.md`.

Status: eight lanes are joined. L8 (scrolling of threads at 120 Hz), the joined review, the check of the Release app and the upload are open.

## Baseline

- goat2 a0ded6bad1.
- Merged in this order: L6 f2d7c9d461, L9 69fb38e103, L7 6aed415cfc, L1 0339ef3643, L2 ada07945ee, L4 22f12ceafe, L3 0b0bc45412, L5 1b81b5c34f.
- L1, L2, L3 and L5 started from the Build 31 branch, which goat2 has as one squashed commit (e7168acd8a). That branch was first recorded as merged
  without a change of any file. Before that, the squashed commit was compared with a merge of the branch into goat2. Only the text catalog, three test
  files and the release entry differ, which are the commits made for that pull request.

## Decisions

- **Bot Chat's way to the end (L3 on L4).** The windowed stack and its keeper of L4 stay. The button calls `goToEnd()`. L3's `noteReaderLeftEnd` is
  gone, because the keeper notices that the reader went up also before the finger is reported. L3's test of that case stays.
- **Floating control (L2 and L3).** The merge was clean and did not compile: L2 took the queue action away, and L3's new button still named it.
- **Marks in a message (L5 on goat2).** goat2 leaves `:mark[...]` out of what is copied, shared and quoted, in the long-press menu that L5
  replaced. The new menu and Quote reply of a whole message do the same. Words selected by hand are quoted as they are read. Copy prompt link still uses
  the original text.
- **Model button (L1 on L7).** It writes the model and the effort, the effort in the language of the app. VoiceOver also names the account.
- **Text catalog.** 4,339 entries in nine languages: the 4,285 of L1, 46 that goat2 added and 8 of the queue strip. None dropped or empty. The older
  texts of the queue strip, such as "1 queued message" and "Hold", are still English and Korean only.
- **A bot's computers** show their plain names. A phone is never "this computer".
- **`HostMarksRenderTests.testThreadRowsInTheComputersArrangement`.** On macOS 27.2 ImageRenderer draws a placeholder in place of a thread row. The rows
  of the app were right. The test now draws them in a window, as other tests here do.

- **Palette (goat2 #7252, found by L4's test on the joined code).** The palette had got two dictionaries for the colours of marks. In the first chat that a
  process opened, SwiftUI then took it for a changed one again and again, and each piece of a reply built every message on screen once more.
  `testAReplyThatIsWrittenLeavesTheOthersAlone` failed in 4 of 4 runs as the first test of its process, and passed in a run with other tests before it. The colours are now part of
  the value itself: 5 of 5. `testThePaletteIsPlainBytes` guards it.

## Verification Proofs

- Rust core built again from a0ded6bad1, because goat2 had changed it: 3,144 exported functions in each slice (3,054 in Build 31), SQLite local, no `ring`,
  slices for device, simulator and macOS. Device slice 59,461,072 bytes. No lane changes Rust.
- macOS 27.2, Xcode 27.2, on the eight joined lanes: `swift build --build-tests -Xswiftc -warnings-as-errors` without warnings. `swift test` without the
  three link tests of `Build26NewTaskListInboxTests`: 7,074 XCTest, 94 skipped, 0 failures, and 904 Swift Testing passed.
- iOS 27.0 simulator (GOAT Dev iPhone) with the Rust core linked, 40 classes (`Build32*`, `Build31Bot*`, `Build30StreamingFeedTests`, `GoatBot*` and the bottom
  tabs): 331 tests, 14 skipped, 1 failed. `GoatBotGenUiTests.testOnlyBotMessagesSpendOneBudgetAcrossProseAndFences` fails with the Rust core since
  before this build (`2026-12-23-ios-bot-cross-thread-ux.md`) and passed here without it.
- `testTheChatStaysAtTheEndOfAFastReply`: 5 of 5 with L4 and L5 joined, and passed in both wide runs.
- `testEveryBotMessageHasItsMenuInEveryState` measured 43.67 of 44 points on this simulator. The edges of the pixels take that third, so the test allows it.
- The simulator build has two older warnings in tests, in `Build25SlowNetRenderTests` and `BotFaceOnScreenTests`.
- Native ratchets and discipline: 0 findings.

NOT RUN: the other simulator suites, the Release app on a simulator, the joined review, a physical phone, VoiceOver, and the opt-in CI jobs.
