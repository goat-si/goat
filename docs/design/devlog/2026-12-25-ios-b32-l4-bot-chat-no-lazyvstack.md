# iOS Build 32, lane 4: a bot chat without a lazy stack

## Goal

A bot chat scrolls by what the finger moved. A reader who scrolled up stays at their line, whatever is written, changed or loaded, and a chat
at its end follows the reply.

## Baseline

- Base: `16b09f6fee` (`goat2`). Only `apps/mobile-ios` and this file change. No Rust crate and no string catalog.
- Reported by the owner on 2026-12-25 for Build 31: the upward bounce that threads had also happens in a bot chat.
- Bot chats still had the `LazyVStack` that Build 30 took out of threads (`2026-12-24-ios-b30-l4-scroll-composer-jitter.md`).

## Causes and decisions

- **Cause.** The lazy stack guesses the height of rows it has not laid out, and several parts of the screen moved the chat afterwards.
- **Fix.** `GoatBotFeedWindow` lays out the rows near the screen in a plain stack, between two spaces of the height of the others.
  `GoatBotFeedOffsetKeeper` alone moves the chat, in the layout pass. Both follow the thread's, whose files this lane could not change.
- **Few rows in one frame.** At most three rows come in, or half a screen. Rows within half a screen of the visible part never wait. Far rows go
  only while the chat rests, twelve at a time. Above 160 rows they also go during a fling.
- **Rows that did not change are left alone.** Each row holds one object, which stays the same until something it shows changes. `.equatable()`
  was not enough: in the first chat a process opened, SwiftUI built every row again for each piece of a reply.
- A long reply used to fold when its last word came. It stays open for somebody who is in the middle of it, also under a new ID.
- Going to a found message or to the unread divider no longer animates. The rows there may not be laid out yet.
- Lane L3 adds the button to the newest message and the gap row. It can call `goToEnd()`. Its changes to `GoatBotFeedPlaceKeeper` go away with
  that file, and `stopFling()` is in the new keeper.

## Verification

The finger is simulated: the test moves the offset, tells the delegate, and tells the keeper of a hand. Red is the base with the
first version of the new tests, where only the delegate was told. A real finger can show other distances there.

| Check | Base `16b09f6fee` | Branch |
|---|---|---|
| Rest after each of 12 flings up through tall replies | 3,750 pt back each time | 0 pt |
| Drag up 300 pt, let go, nothing runs | 330 pt | 0 pt |
| `testTheChatStaysAtTheEndOfAFastReply`, 20 times under load | 1 of 20 passed | 20 of 20 passed |
| Reply of 32,000 letters, looks at which the chat was not at its end | 2 | 0 |
| Reader 120, 1,500 and 9,000 pt up while 32,000 letters are written and older rows change | 0 pt | 0 pt |
| Older pages, with and without a finger | not run | 0 pt |

These passed on the base as well, so they are guards and no proof of a fix: single drags up, the reader above during a reply, and reading the
screen for VoiceOver during a reply. The endless layout was not reproduced on the base.

All on `ca6cb42d8b`, the last commit with code, except where the base is named:

- iOS 27.3 simulator, the classes `Build27*`, `Build30*`, `Build31Bot*`, `Build32Bot*` and `GoatBot*`: 457 tests, 5 skipped, 0 failures.
- 20 of 20 each, with busy loops on a quarter of the cores: `testTheChatStaysAtTheEndOfAFastReply`,
  `testAReaderStaysWhileTheReplyGrowsAndOlderMessagesChange`, `testAnOlderPageMovesNothingInAnyFrame`,
  `testALongReplyIsFollowedWithoutABlankFrame`, `testReadingTheScreenWhileAReplyIsWrittenEnds`.

- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test`, without the three hanging link tests of `Build26NewTaskListInboxTests`: 6,890 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests passed.
- `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts`: 0 findings.

NOT RUN: a phone, a real finger with its fling and bounce, frame times at 120 Hz, a spoken VoiceOver pass, a VoiceOver page or a tap on the
status bar (animated scrolls do not run in the test window, not even in a plain `ScrollView`), the app paired with a host, screenshots, the
merge with lane L3, CI, TestFlight.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only. Two rounds.

- Round 1 (`52eff61e1f`): FAIL, 1 P1, 4 P2, 5 P3. P1: a chat that fitted the screen again stopped following its end. The P1, the P2 and three P3
  are fixed.
- Round 2 (`ca6cb42d8b`, the last commit with code): PASS, 0 P0, 0 P1, 0 P2, 4 P3.

## Open

- A reader a little above the end closes the keyboard, and the chat comes to its end without following it. Threads do the same.
- The new ID of a saved reply is known for one change of the rows only. A second change in the same screen update folds the reply.
- A streamed reply with hardly any words can be taken for another one, which then opens.
- The test of a reply saved under another ID looks once and allows 60 pt.
- Threads can recover from a blank feed. A bot chat has no such fallback.
- `Build30ComposerQuietTests`, about the thread composer, which nothing here changes, failed in 2 of 9 runs of this branch, with 60 updates of
  the editor for 15. It passed in all 7 runs of the base. The cause is not known.
- `Build23StorageMediaCacheTests.testStorageMeasuresAndClearsCacheFilesButKeepsStagedAttachments` failed in one full run and in
  1 of 3 repeats on earlier code of this branch, and passed in the last full run. It measures cache folders that other processes on the Mac also write. It was not run on the base.
