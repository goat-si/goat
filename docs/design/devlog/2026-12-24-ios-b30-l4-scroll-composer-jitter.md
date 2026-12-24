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

VERIFICATION_PLACEHOLDER

## Review

REVIEW_PLACEHOLDER

## Open

- `Build27BlankFeedTests.testFoldingATallTurnDuringARunKeepsRowsOnScreen` (owned by lane L2, not touched) fails on this branch at its height check. It expects
  2,000 pt more when the turn opens. With real heights that is 15,402 to 16,326 pt, 30 command rows of 28 pt. The old number came from the average
  heights. The coordinator ruled that L2 relaxes the check and that the merged tree is tested. The checks for blank frames in that test pass.
- `ThreadFeedEagerRows` (lane L2) and the bottom-follow helpers of `ThreadFeedScrollTracker` are no longer used by this feed. Existing tests still call them.
- The bot chat still has a lazy stack and the old stabilizer.
- SwiftUI still calls the update of the editor once for each snapshot, because the thread screen hands down its environment. Nothing is written then.
- The composer and the floating Latest button both use Liquid Glass. A reported fault of iOS 26.0 to 26.2 with two glass surfaces during a keyboard drag was neither
  reproduced nor ruled out here, and nothing was changed for it.
