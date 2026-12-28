# iOS: main thread checks in the composer and the scroll measurements

## Goal
Typing in the composer while the thread is dragged cannot end the app through a main thread check that SwiftUI runs on another thread.

## Baseline & Audit Evidence
Base `goat2` @ `5fdcd83582`. Reported 2026-12-29 by the owner: on iOS the app sometimes ends when the thread is pulled up while typing in the
composer. The crash log was not available for this work. **The cause of the reported crash is not confirmed.**

Observed in the code of the base:
- `ComposerQuietEditor.swift:16-20`: `==` ran its comparison inside `MainActor.assumeIsolated`. Called from a background queue in a test, the
  real comparison ends the process: `SIGTRAP`, `_dispatch_assert_queue_fail`, `_swift_task_checkIsolatedSwift`, `MainActor.assumeIsolated`,
  `ComposerQuietEditor.==`.
- `onScrollGeometryChange(for:of:action:)` takes a transform that is not `@Sendable`. A closure written in a view's body then belongs to the main
  actor, and Swift 6 adds a check for it. The compiled module had that check in the transform of all six files that measure a scroll view:
  the thread feed, the box of an opened work group, the Threads list, the bot chat (two) and the captions of a voice call.

Inferred: SwiftUI may compare views and measure a scroll view on its render thread (`com.apple.SwiftUI.AsyncRenderer`). Public reports describe
crashes of this kind. It was not observed here. A probe in a test bundle counted no call off the main thread, but its control, an animated shape,
did not leave the main thread either, so the probe says nothing.

## Decisions
- `ComposerQuietEditor` takes the values it shows when it is made, as one plain value, and compares only that. The same eleven values as before
  count, plus the text and the owner. Closures still do not.
- The transform of the thread feed starts with `{ @Sendable geometry in`. It only calculates with the geometry. The action stays on the main actor.
- A test reads the feed's source and fails for a transform without `@Sendable`. A closure that moves into a stored property loses the check by itself, so a
  test that calls such a property would have passed without the fix.
- Read for re-entrant layout, and left unchanged because no fault was found: `ThreadFeedOffsetKeeper` (`isLayingOut` and `isMoving` guard its own
  layout and offset changes, and it forces layout only from a display frame, a queued block or a jump) and the `contentOffset` of
  `ComposerKeyTextView` (it reads `contentSize` once and calls the superclass).

## Proofs
Recorded with the final commit.

## Open
- The owner's crash log. `AsyncRenderer` together with `_dispatch_assert_queue_fail` confirms this cause. Any other stack is another defect.
- `ThreadOpenViews.swift:61`, the loading skeleton of a thread, passes `containerRelativeFrame` a closure with the same check. Not changed here.
