# iOS: main thread checks in the composer and the scroll measurements

## Goal
The comparison of the thread composer and the scroll measurement of the thread feed no longer check for the main thread, so SwiftUI can run both on
another thread without ending the app.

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
crashes of this kind ([Swift Forums](https://forums.swift.org/t/equatable-protocol-and-view/75935),
[philz.blog](https://philz.blog/mysterious-runtime-crashes-in-swift-6-language-mode/), read as search summaries only). It was not observed here. A probe in a test bundle counted no call off the main thread, but its control, an animated shape,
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
iOS 26.0 Simulator, Xcode 27.0, Debug, without the Rust client core. The test target needed a local guard in `ThreadsListEdgesTests.swift` to
build without that core. The guard is not part of this change.

- Before: `testTheComposerIsComparedOffTheMainThread` ends the test process with the stack above. The source test fails for the feed, in an
  earlier form that read all files. The compiled transform of the feed has a main thread check.
- After: the compiled `ComposerQuietEditor` and the transform of `ThreadFeedScrollView` have none.
- `OffMainScrollAndEditorTests`, `BlindSpot1ImeThemeMarkdownTests`, `ThreadDetailComposerTests`, `S8P8ComposerFocusHookTests` and
  `Build30FeedWindowTests`: 43 of 43 pass.
- `node scripts/check-ratchets.ts`, `node scripts/check-native-mobile-ratchets.ts` and `node scripts/check-discipline.ts`: exit 0.
- Independent review of `fea4a65289`: PASS, 0 P0, 0 P1, 1 P2, 4 P3. The P2 and three P3 were about this entry and are fixed. The fourth is
  under Open.

NOT RUN: the suites that open a window (`Build30ComposerQuietTests`, `Build30ComposerSteadyTests`, `Build32ComposerGrowthTests`,
`S8P11ComposerBlurTests`, `S8P11ComposerSlotIOSTests`, `Build26ScrollUpPaginationTests`, `Build31HistoryOscillationFeedTests`,
`Build22LiveUXKeyboardScrollTableTests`, `Build30StreamingFeedTests`). The Simulators of the build machine stayed in their first start, and a
window waits for its end.
NOT RUN: Hangul typed while the feed is dragged on the fixed code, real touches, iOS 27, a physical iPhone, a build with the Rust client core, a
build with warnings as errors, `swift test` on macOS (not allowed on the build machine), light and dark screenshots.

## Open
- The owner's crash log. This change covers the crash if the thread that ended shows `_dispatch_assert_queue_fail` below `ComposerQuietEditor.==` or
  below the transform closure in `ThreadFeedScrollView.body`. `AsyncRenderer` with that assertion alone is not enough, because the transforms
  below end the app in the same way. Any other stack is another defect.
- Six transforms in five files keep their check here. Branch `fix/ios-crash-class-sweep` owns them: `ThreadWorkLogHeaderViews.swift:715` (the box of an
  opened work group, which is part of the thread), `ThreadsScrollOffset.swift:125` and `:132` (one for each platform), `GoatBotChatView.swift:454`,
  `GoatBotChatView+Scrolling.swift:156` and `LiveVoiceV2OverlayView.swift:226`.
- `ThreadOpenViews.swift:61`, the loading skeleton of a thread, passes `containerRelativeFrame` a closure with the same check. Not changed here.
- The test of the feed reads the source, so it guards the spelling in one file. A wrapper that takes only a `@Sendable` transform would let the
  compiler guard every call.
