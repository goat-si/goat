# iOS Build 32, lane 3: a new line at the end of a thread, Find in a long reply, and the way down in Bot Chat

Branch `goat2_ios_b32_l3_feed_newline_find_bot_jump` off `origin/pr/ios-native-tf31-build31` at `1815942bba`. Only `apps/mobile-ios` and this file
change. No Rust crate, FFI, `Cargo.lock` or `Localizable.xcstrings` change. The three items come from the Build 30 QA run (P2-1, P2-3, P2-8), the fourth
from the combined review of Build 31.

## 1. A new line at the end of a thread

**What the 70 pt are.** The composer has one row of 44 pt. With a second line the text gets a row of its own above the buttons: 10 + 56 + 4 + 44 = 114 pt.
So the first new line takes 70 pt and each further one 20 pt. The feed gives exactly that. Measured on the base in every display frame and at every
change of the offset: one move for each line, and 16 pt between the newest message and the composer in all frames. The same holds for a wrapped line, a
line taken back, a short thread, the room of a keyboard, a running turn, and a reader who came back to the end. The layout of the composer is the design
and did not change.

**What was wrong.** A reader who stops 10 to 47 pt before the end counts as being there, and no Latest shows. The feed did not follow its end any more, so
the composer went over the newest message: the distance went from 6 to -64 pt with the first new line.

**Fix.** `ThreadFeedOffsetKeeper.settle` keeps the distance to the end for such a reader, in the layout pass that changes the size, in both directions. It
applies to the keyboard as well. A reader further up is not moved.

## 2. The way down in Bot Chat

Bot Chat only had the pill for new messages. Now it shows the button of a thread (`SubagentFloatingCapsuleView`, the same view, so the same glass, size,
label and place) when the reader is more than 48 pt away from the end. While new messages wait the pill stands there instead. Both stop a fling, go to the
end and follow it again. The pill used an animated scroll before, which can stop short in a lazy stack.

- **A drag that was not noticed.** The position can be reported before the drag is, and is not reported again. The chat then went on following and jumped
  back to its end when the finger was lifted (seen on the base with 900 pt). The chat now looks at the position once more when the drag is reported.
- **A layout without an end.** An earlier version read the number of new messages in the button and not in the chat. The chat then did not lay out
  its rows again when the reader left the end. Going through the accessibility tree in that state sent SwiftUI's lazy stack into an endless
  layout, in about 1 of 6 runs. The base never did in 15. With the number read by the chat, as on the base, it did not come back in 10 repeats of
  the Bot Chat tests.

## 3. Find in a long reply

Find put the end of a message at the bottom of the screen, whatever the match was. In the test the match was 2,800 pt above the screen.

- The reveal now carries the match (`ThreadScrollAnchorState.findMatch`). A hit from the history search does too.
- `ThreadFeedMatchLocator` finds its line. Each text view of the message is matched to its stretch of the source first, never to a line of code. The match
  is then looked up in the text view that holds it, by the letters around it.
- Code, tables and closed folds are SwiftUI text without line positions. A match there is placed by its line between the texts above and below.
- When the end of the message shows the match, nothing changes. Otherwise the line goes to the upper third of the room under the find bar.
- When that message changes its height, the line keeps its place on the screen for five seconds, or until the reader or anything else moves the feed.
- A later reveal wins over one that still waits for its row, and the delayed jump of a history hit gives way to a later match and to a finger.

## 4. A hole in Bot Chat

After a long absence the newest page can start far after what was read. While the lines between are on their way, Bot Chat now shows "Loading the messages in
between." there, the same words as a thread. `GoatBotFullViewModel.windowRows` puts the row in, and takes it out when the hole closes. There can be
several holes, and each keeps its mark while the computer still closes them.

## Found on the base and not changed

- Dragging up from a long live reply lays out the rows above anew, and the chat shifts by about 1,900 pt under the finger.
- Scrolling 900 pt up in a chat of 40 short messages by an animated scroll left the chat without any row on screen (Simulator, position set by the test).
- Find in Bot Chat puts the middle of a long message in the middle of the screen, not the match.
- The label "Scroll to end" has no Korean text, in a thread and in Bot Chat.

## Review

Independent, read-only, Opus 5.6 at high effort, two rounds. No P0 or P1 in either.

- **Round 1, 8125d788bf: PASS, three P2.** All three are changed: a short thread is not put above its top, the found line keeps its place on the screen
  instead of being placed anew, and every hole in Bot Chat keeps its mark.
- **Round 2, 70e17d80db: PASS, one P2 and five P3.** Changed afterwards in 427cc702ea, which no reviewer has read:
  - P2-1: right after Find the newest message did not rise with the composer. The test went from 17 to 317 pt from the end before the fix.
  - P3-1: a hole lost its mark when the row after it moved into the new page.
  - P3-5: a touch without scrolling left an old height in the hold.
- **Open, P3:**
  - P3-2: two equal emoji or marks on both sides of a picture are taken for the first one.
  - P3-3: within five seconds of Find, a row above the match that changes its height can move the found line.
  - P3-4: within the same time, a fold opened above the match in the same message moves away from the finger.

## Checks

Each of the first three items had a Simulator test that failed on the base first: the distance of 6 to -64 pt, no button in Bot Chat, and a match
2,800 pt above the screen. Two later tests are guards only, because they pass without their fix too: `testAShortThreadIsNotLeftAboveItsTop` and
`testTheMatchStaysWhileItsMessageChangesItsHeight`.

On 70d2cb9745, with other lanes building on the same Mac (load 39 to 340):

- `swift build --build-tests -Xswiftc -warnings-as-errors`: complete.
- `node scripts/check-native-mobile-ratchets.ts --ios` and `node scripts/check-discipline.ts`: 0 findings.
- Simulator, `Build30ScrollPhysicsTests`, `Build31BotRowsTests` and all `Build32*`: 43 tests, 0 failures.
- macOS `swift test`, last run, started at load 39: 6,835 XCTest and 904 Swift Testing tests, 0 failures.
- The macOS run before it, under heavy load: **2 failures** in XCTest.
  - `Build31BotHistoryTests.testNothingIsMissingAfterALongTimeAway` fails when the Mac is slow. Alone and repeated: 5 of 20 on the base, 6 of 20 here.
  - `Build23StorageMediaCacheTests.testMachinePurgeEmptiesTheURLCaches` failed once and passed 5 of 5 alone. This branch does not touch that code. It was
    not repeated on the base.
- In two earlier full macOS runs, `SettingsProviderDraftRaceTests.olderResponsePreservesNewInteractionDraft` failed as well (it waits two seconds). It
  passed in all 40 repeats, 20 on the base and 20 here.

Wide Simulator run on the final code (`Build30*`, `Build31*`, `Build32*`, `GoatBot*`, `ThreadFeed*` and six older feed suites): **548 tests, 0
failures**, 5 skipped.

- An earlier run failed in `Build30StreamingFeedTests.testAnOpenedReplyStaysOpenInTheLazyStack`, as on the base when other suites run first. A log
  of the hand-over showed that the app was right: the opened reply went to the lazy stack and was not laid out for many rows. SwiftUI then laid it out
  again just before the test looked. The test now checks that the reply was away once. A reply that never leaves is always laid out and still fails it.
- `S8P11ColumnKeyboardIOSTests.testOpeningTheSlashMenuDoesNotMakeTheComposerTaller` and
  `S8P11ComposerSlotIOSTests.testTheShownSlotKeepsItsSlashMenuVisible` fail here and on the base. They were in an earlier run and are not in this one.

NOT RUN: three tests of `Build26NewTaskListInboxTests` on macOS, which hang there (`testALinkInADecisionOpensItsThread`,
`testALinkInAQuestionOpensItsThread`, `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`).
NOT RUN: a review of what came after round 2: 427cc702ea, 70d2cb9745 and the change of the opened reply test (two rounds were the limit).
NOT RUN: a physical iPhone, an iPad, a paired host, a pull request, TestFlight.
