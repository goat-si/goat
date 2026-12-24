# iOS Build 30: feed that jumps, composer that flickers and shakes the messages (lane L4)

## Goal

On the thread screen of the native iOS app a scroll moves the messages by what the finger moved, the end of the feed is the end, nobody
who scrolled up is taken back, and typing changes nothing but the draft.

## Baseline

- Base: `90432ec904` (`goat2`). Reported by the owner on 2026-12-24 for TestFlight 1.0.0 (29), with three screen recordings.
- Three faults: small scrolls that jump by screens or snap back, also in an idle thread; text that flickers while tools run; messages
  that move up and down while the composer gets a new line.

## Causes and decisions

### The feed

- **Cause.** A `LazyVStack` gives rows it has not laid out the average height of those it has. Each long reply that came on or off the screen moved
  the end of the feed by thousands of points. Build 29 took the last rows out of the stack, the ones above stayed in it.
- **Cause.** Several parts moved the feed afterwards: a scroll to the end 32 ms after each change of size, a stabilizer that went up some
  rows and down again, and a recovery that ran when the finger was lifted. The recovery took a gap under the last row as a reason to move
  everybody (`ChatFeedTailPlacement.isStranded`), and a feed that measured near its end for a moment counted as following it again.
- **Fix.** `ThreadFeedWindow` lays out the rows near the screen in a plain stack. Above and below stand two spaces with the real heights of the other rows,
  or a guess for each that was never laid out. `ThreadFeedOffsetKeeper` is the only one that moves the feed. It runs in the layout pass,
  before anything is drawn: a feed that follows is put at its end, for everybody else the top row on screen stays where it is.
- A streamed reply gets another row ID when it is saved, and the next reply can take its row before that. The keeper remembers for five seconds how far the reader was
  in such a row, and goes there again when a new row of about that height arrives.
- Once a reader has scrolled away, only their own return to the end, Latest or a send makes the feed follow again.
- The feed now rests at its real end. Before, it stopped 16 pt short, because the scroll target was inside the padding.
- **Why not a `UICollectionView`.** The environment of the rows, pull to refresh, keyboard dismissal and the find and history code hang on the SwiftUI scroll view.
  The faults came from the guessed heights and the many writers, and both are gone without a new container.

### The composer

- **Cause.** Each letter wrote the attributes of the whole draft again, also without any token in it. Each snapshot of a running turn updated the
  editor four times. The capsule changed its height at once while the text in it moved for 180 ms.
- **Fix.** Plain text gets no attributes. `ComposerQuietEditor` leaves the text view alone when nothing it shows has changed. The animation is gone.
- A line is 20 pt high whether it has Hangul in it or not. The text view can always scroll, and does so only with more than six lines.

## Verification

Observed on 2026-12-24 at `70e56a50b0`, the last commit with app code. The screens are real ones in a window of the simulator, looked at in each display frame. The finger
is simulated: the test moves the offset and tells the scroll view's delegate about the drag.

| Check | Base `90432ec904` | `70e56a50b0` |
|---|---|---|
| Flings through replies of 9,000 letters, with a rest after each | 25 frames with a stray move, other rows on screen after the finger was gone, 1 blank frame, 16 pt back after each try at the end | 0, 0, 0, at the end |
| Drag up a little and let go, nothing runs | 29 pt back | 0 pt |
| Read further up while 12 tool calls and a reply arrive | moved 3 to 9 pt | 0 pt |
| New line, 1 to 4 lines | end of the feed 9,700 to 9,900 pt away for a frame, then back | gap of 16.0 pt in each frame |
| Type on one line | 0 pt | 0 pt |
| 15 tool calls while a draft stands | 60 updates of the editor | 15, nothing written |
| 18 letters of plain text | 18 rewrites of all attributes | 0 |

- An earlier version of the finger, an animated scroll on iOS 26.0, showed more on the base: 166,326 pt short of the end, and the reader back at the end each time. With
  the drag calls on iOS 27.3 that size was not seen again. Single drags up and down pass on the base there.
- The composer looked the same in every picture on the base too, and Hangul in composition survived. These two tests are guards, not proof of a fix.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test`: 6,545 XCTest tests, 89 skipped, 0 failures, and 878 Swift Testing tests passed. Left out are the three link tests of `Build26NewTaskListInboxTests`.
- iOS 27.3 simulator, without the Rust core, 218 classes of the feed, composer, keyboard and thread screen: 1,714 tests, 14 skipped. Three tests fail. Two fail the same way on the
  base (`S8P11ColumnKeyboardIOSTests.testOpeningTheSlashMenuDoesNotMakeTheComposerTaller`, `S8P11ComposerSlotIOSTests.testTheShownSlotKeepsItsSlashMenuVisible`). The third is under Open.
- `scripts/check-native-mobile-ratchets.ts`: 0 / 0 / 0 / 0. `scripts/check-discipline.ts` against the base: 0 findings.

NOT RUN: a phone, a real finger with its fling and bounce, VoiceOver, rotation, split view, the real Hangul keyboard, the app paired with a host, screenshots for a pull request, the remaining simulator
classes, an iOS build that links the Rust core, memory and time with 1,000 rows, CI, TestFlight.

### With the other lanes

After the push, `47b3c8ddc6` gave `ThreadFeedRowMarker` its `isLazy` parameter back. The bot chat of lane L2 (`goat2_ios_b30_l2_stability_p2`) uses it, so the branches merged without a text
conflict but would not have compiled. Then `47b3c8ddc6` was merged on trial with `goat2` and the Build 30 lanes L1, L2 and L5 as they stood on the remote. Observed on that tree:

- Build with warnings as errors: clean. `swift test`: 6,639 XCTest tests, 90 skipped, 0 failures, and 904 Swift Testing tests passed, without the three link tests.
- **iOS 26.0** simulator, 244 classes, now with the bot chat: all tests of this lane pass with the numbers above, and so does L2's new version of the fold test. Four tests fail. Two are the `/` menu tests.
  The other two are L2's `Build30StreamingFeedTests.testAReaderOfTheBotChatKeepsTheirPlace` and `testTheChatStaysAtTheEndOfAFastReply`. They fail 3 of 3 times on L2's branch alone too, so this lane does not
  cause them.

## Review

Independent review by Claude Opus 5.6 at high effort, reading only. Two rounds, the most that is allowed.

- Round 1 (`f6b135cada`): FAIL, 0 P0, 2 P1, 4 P2, 2 P3. P1: a turn that folds up could move its reader far away. P1: a reply that grew under a resting finger ended following. All are fixed in `89fbc20394`.
- Round 2 (`89fbc20394`): FAIL, 0 P0, 1 P1, 1 P2, 1 P3. P1: a reader in the middle of a streamed reply lost their place when it was saved, because its row gets another ID. All three are fixed in `70e56a50b0`.
- No reviewer has read `70e56a50b0` or `47b3c8ddc6`. The coordinator ruled that the integrator reviews what came after `89fbc20394` before the merge. The proof for its P1 is `testAReplyThatIsSavedKeepsItsReader`, which moves by about 3,600 and 4,000 pt at `89fbc20394` and by 0 pt after the fix, and the unit tests of the rule.
- That fix also answered an open question of the review: SwiftUI cuts the offset by itself when the content gets shorter, before the rows are laid out.

## Open

- `Build27BlankFeedTests.testFoldingATallTurnDuringARunKeepsRowsOnScreen` (lane L2, not touched) fails on this branch alone. It expects 2,000 pt more when the turn opens. With real heights
  that is 15,402 to 16,326 pt, 30 command rows of 28 pt. L2's branch counts the rows instead, and that version passes on the trial merge.
- `ThreadFeedEagerRows` (lane L2) and the bottom-follow helpers of `ThreadFeedScrollTracker` are no longer used by this feed. Existing tests still call them.
- The bot chat still has a lazy stack and the old stabilizer.
- SwiftUI still calls the update of the editor once for each snapshot, because the thread screen hands down its environment. Nothing is written then.
- The composer and the floating Latest button both use Liquid Glass. A reported fault of iOS 26.0 to 26.2 with two glass surfaces during a keyboard drag was neither
  reproduced nor ruled out here, and nothing was changed for it.
