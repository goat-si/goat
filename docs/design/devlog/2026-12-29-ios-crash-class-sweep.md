# iOS crash class sweep

## Goal

Fix the places in `apps/mobile-ios` where the app could end itself for one of these reasons: a main-actor check on a background
thread, an isolated deinit outside a task, a row index the model no longer has, a key that a computer sends twice, or a number
too large for `Int`.

## Baseline & Audit Evidence

Baseline `5fdcd8358238318adedbfcb2dc0a842d2cde4b8c`, audited 2026-12-29. Paths are under `apps/mobile-ios/Sources`.

- **Scroll transforms (observed in SIL).** `onScrollGeometryChange` does not declare its transform `Sendable`, so a closure written in
  a main-actor view gets a main-actor check. SwiftUI may run it on another thread, where the check ends the app. Six files had it.
  `ThreadFeedScrollView.swift` belongs to another lane and is not changed here (#7722).
- **System callbacks (observed in SIL).** The same check was in `MobileLoginBrowser.swift`, `SettingsChannelAuthorization.swift`,
  `ThreadOpenViews.swift` and `SceneState.swift`.
- **Isolated deinits (observed on iOS 26.0).** Releasing the last reference in a plain main queue turn aborts with `pointer being freed
  was not allocated`. Four classes had one.
- **Row headings (inferred from the code).** `NotesRouteView.swift` and `FilesContentSearch.swift` read `index - 1` from the live model
  inside a lazy row, which can be built again after the model has fewer rows.
- **Duplicate keys and large numbers (observed in tests).** `Dictionary(uniqueKeysWithValues:)` and unchecked `Int` conversions ended
  the test process on data a computer could send.

## Decisions

1. Mark the transforms and callbacks `@Sendable`. The two structs that `ThreadWorkGroupDetailList` used in its transform moved out of the
   generic view, so that the closure does not capture the type of its content.
2. Use plain deinits. `NewTaskPendingDraftList` keeps its observers in tokens that end themselves. `WatchConnectivitySessionDriver` needs no
   deinit, because its mailbox answers the Watch when it goes away. `GoatTerminalCoreView` frees its surface under
   `MainActor.assumeIsolated`, which relies on UIKit releasing views on the main thread.
3. Rows ask a copy of the list they were made from, through `Array.startsGroup(at:by:)`.
4. The latest entry wins when a key comes twice, as in the Swift fallback of `RustThreadBoardProjectorBridge`. The board member list drops
   the older entry too.
5. `uint64Value` returns nil for text above `Int64.max`. A number read by it never was above that. This covers about 40 conversions to
   `Int`. The pool owner's `generation` and `rosterRevision` are text over the whole `UInt64` range, so they are read directly.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ios-crash-class-sweep` | IOS-CRASH-SWEEP | `apps/mobile-ios` | Not landed (2026-12-29) |

## Verification Proofs

All on the baseline plus this change, with Xcode on an iOS 26.0 simulator. The Rust client core was not linked, so the Swift fallbacks ran.

- New tests on the old source, each run alone: 14 of 17 in `CrashClassSweepTests` crash or fail. Two pass, because one covers a new
  helper and the other guards the pool owner's counters. One could not run.
- The same tests on the new source: 16 pass and one could not run.
- 28 other affected classes: 286 tests pass, two skip themselves and none fail. They ran before the pool owner and folded turn edits.
  Six classes, two of them again, ran after those edits, and their 120 tests pass.
- Some tests hang on this simulator. Five that do not obviously draw a screen hang on the old source too. The others draw a screen or
  a terminal and were not compared.
- SIL of each file with a changed closure or deinit, compiled alone: the nine closures go from one main-actor check to none, and no
  call to the isolated deinit runtime is left in the four classes.
- `xcodebuild build` with `SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`, as in `native-ios.yml`: passes.
- `check-discipline.ts`, `check-native-mobile-ratchets.ts` and `check-ratchets.ts`: pass.
- NOT RUN: `testTheTerminalViewCanBeReleasedOutsideATask` and other tests that need UIKit. SpringBoard did not finish starting on the
  simulator, also after an erase.
- NOT RUN: the terminal view test classes, for the same reason.
- NOT RUN: the full Swift suite, `swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test`, and any build or test with the
  Rust client core linked.
- NOT RUN: a physical device and screenshots.

## Open Gaps

1. The terminal deinit is checked in SIL and by review, and its test has not run. Run it on a simulator that starts normally.
2. The row heading crash was not reproduced. Only the new helper has a test.
3. CI runs the Swift tests on macOS only, so the Watch and terminal tests do not run there.
4. The terminal project and pull request count fixes have no test.
