# iOS Build 33, lane 2: the keyboard that is not there, on three more screens, and tests that kept failing

## Goal

Lane 9 of Build 32 fixed the bottom tabs, which took every `keyboardWillShow` for a keyboard. Do the same for the other screens that listen
to it. Then remove the four iOS tests that failed in one build after the other, by fixing the app where the app was wrong.

## Baseline & Audit Evidence

Base 009d00126f (`pr/ios-native-tf32-build32`). iOS 27.3 Simulator, iPhone, Xcode 27.3.

**Keyboard.** Once the keyboard has been used, UIKit posts a show with an empty or an old frame on every turn, with no hide after it.

| Listener | On the base |
|---|---|
| `TerminalView` | After the first turn with the keyboard down, the key bar stays and the button that brings the keyboard is gone. It stays through further turns |
| `BotFaceTypingWatch` (`BotFaceTouch.swift`) | The large face looks down on every turn, though nobody types |
| `ThreadPendingQuestionCard` | With a focused answer and no keyboard on the screen (a hardware keyboard), the card scrolls on every turn. Found by the pre-launch audit as P2-6 |

There is no other listener for a show in `apps/mobile-ios/Sources` besides the bottom tabs.

UIKit stops posting these shows after a turn with the keyboard up. A test that types through a turn first therefore passes on the base.

**Tests.**

| Test | Cause | Kind |
|---|---|---|
| `S8P11ComposerSlotIOSTests.testTheShownSlotKeepsItsSlashMenuVisible` | See below | **Fault of the app** |
| `S8P11ColumnKeyboardIOSTests.testOpeningTheSlashMenuDoesNotMakeTheComposerTaller` | The thread of the test waits for an answer. Since Build 8 the first letter brings the line "Answer the question above before sending feedback.", 15.67 pt and 8 pt of space. The test took that growth for the menu's, and the menu was not even open, for the reason above | Old expectation |
| `S1ShellAccessibilityTests.testAccountPopoverRowsAreReachable` | The dimmed area is called "Close" since Build 12, no longer "Close account menu". Every row can be reached | Old expectation |
| `Build31BotHistoryTests.testNothingIsMissingAfterALongTimeAway` | A refresh waits two seconds for the lines between the new page and the old ones (`gapWait`), then shows the messages with a gap and heals later. A slow Mac needs longer, and the test looked at the gap | Wall clock in the test |

The fault of the app: when a draft is set from outside, `ComposerTextEditor.updateUIView` sets the text, and UIKit reports the new caret at once,
during SwiftUI's update. SwiftUI drops that change ("Modifying state during view update"), but the editor remembered the caret as reported. A tap
at that same place was then no news, so the `/` and `@` menus did not open behind a restored draft until the next letter. Logged on the base:
caret 1, state before 0, state after 0, then the tap at 1 was skipped.

## Decisions

- **One reading of the notification.** `WorkspaceKeyboardState+Notifications.swift` has what lane 9 wrote in `WorkspaceShellView.swift`, moved and not
  changed: the frame reaches the bottom edge, and something that takes typing has the focus. The bottom tabs and the terminal keep a state, the bot face
  and the question card ask once per show.
- The terminal still reacts to `keyboardWillHide`, so its key bar leaves together with the keyboard. It now listens to `keyboardDidShow` too, as the tabs do.
- With a hardware keyboard and no bar on the screen, the terminal shows no key bar any more, but the button that brings the keyboard. Its frame is
  empty, as in a turn.
- **A caret that moved during an update is forgotten, not remembered.** The next move counts wherever it goes. Remembering the older one instead would
  hide a tap that goes back to it after a menu's pick. `testACaretSetFromOutsideDoesNotHideTheNextTap` guards that. No menu opens by itself when a
  thread with a draft opens.
- The history tests set `gapWait` to two minutes and wait for the change of the rows itself. `testNothingIsMissingAfterALongTimeAway` has no sleep and no
  polling any more. `testAGapShowsUntilItsLinesCome` is new and holds the lines back, so the gap and its healing are covered on purpose now.
- Two old compiler warnings in Simulator tests are gone: a captured variable that changed later (`Build25SlowNetRenderTests`), and a weak variable that
  never changed (`BotFaceOnScreenTests`).

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_ios_b33_l2_keyboard_rotation_and_test_stability` | iOS Build 33, lane 2 | this entry | 009d00126f |

`ComposerTextEditor.swift` and `WorkspaceShellView.swift` were outside the lane's first list. The coordinator confirmed that no other lane has them.

## Verification Proofs

Mac Studio, Xcode 27.3, iOS 27.3 Simulator (`GOAT Dev iPhone`), each run under the simulator lock. The app code is final at 11ef05e236. The commit after it adds
one test and this entry.

| Check | Base | This branch |
|---|---|---|
| `KeyboardShowGuardTests`, recorded notifications, without a host app | 3 of 3 fail | 3 of 3 pass |
| Real keyboard and real turns in a host app, terminal | fails, 8 checks | passes |
| The same, bot face | fails: 2 looks down in two turns | passes |
| The same, question card: a real keyboard still brings the answer into view | passes, as it should | passes |
| `WorkspaceDockRotationTests` in the host app, after the guard moved | not repeated | 5 pass, the iPad test skipped |
| The three Simulator tests of the table above | fail | pass |
| `testACaretSetFromOutsideDoesNotHideTheNextTap` | fails with a weaker fix that keeps the older caret | passes |
| `testNothingIsMissingAfterALongTimeAway` on macOS, 4 at once at background priority | 71 of 72, the failure shows the gap row | 40 of 40 |
| The same alone, normal and background priority | not run | 20 of 20 each |
| `testAGapShowsUntilItsLinesCome` on macOS, normal and background priority | new | 20 of 20 each |

- The base fails the history test at once when `gapWait` is zero: 38 rows with one gap. At background priority one refresh took up to 1.3 of its 2 seconds.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: 0 warnings.
- `swift test` without the three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up: 7,076 XCTest, 95 skipped, 0 failures, and 904 Swift
  Testing passed. The run before it had one failure, `Build23StorageMediaCacheTests.testStorageMeasuresAndClearsCacheFilesButKeepsStagedAttachments`, which
  measures a folder that other test processes on the Mac write to. It passed 20 of 20 alone.
- Simulator, the fixed suites on the final code: 54 tests, 9 skipped, 0 failures.
- Simulator, 117 classes around the composer, terminal, question card and bot face: 1,240 tests, 14 skipped, 2 failures, both in `Build30ComposerQuietTests`
  (Open Gaps).
- `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts`: 0 findings.
- Independent review, Claude Opus 5.6, high, reading only, one round on 11ef05e236: PASS, 0 P0, 0 P1, 2 P2, 5 P3. One P2 is fixed by the new gap test, the other is
  the first open gap. The new test was not reviewed.

NOT RUN: a phone, an iPad, a hardware keyboard, iOS 18 to 26, Display Zoom, the Release configuration, the opt-in CI jobs, TestFlight.
NOT RUN: `BotFaceOnScreenTests`, which need the Rust core. Its warning was reproduced and removed in a separate file with the same compiler.
NOT RUN: Light and Dark evidence for a pull request.

## Open Gaps

- **iPad, floating or split keyboard.** The rule wants a keyboard that reaches the bottom edge. If iPadOS posts a show for a floating one, the terminal shows no
  key bar for it any more. Not known, and to be tried once on an iPad.
- **`Build30ComposerQuietTests` fails on the base too**, when other suites run first: 5 of 7 runs of the base and 4 of 8 of this branch, mostly with
  60 updates of the editor for 15. Alone it passed 12 of 12 on both. Lane 4 of Build 32 saw the same. The cause is not known.
- `Build22NewTaskAndAttachmentsTests.testAShareOpenedWithoutAProjectGetsOneOnTheNextLaunch` failed in 1 of 8 Simulator runs of this branch, at a load above 90, and
  in none of 7 of the base. Not looked into.
- After a draft is set from outside, the composer does not know the caret until the person taps or types, as before. Dictation in New Task could put its words
  at the start of a restored draft. Found by reading in the review.
- CI does not run `KeyboardShowGuardTests`, as it needs iOS. Three of its six tests need a host app with a scene and skip in the package runner. The host app
  was a scratch project and is not in the repository.
- `ChatKeyboardDismissSupport.swift` and `GoatKeyboardCommandsHost.swift` keep their own lookups of the focus.
- The limits that lane 9 noted for the shared rule hold for these screens too: selected text that cannot be edited counts as typing, and the focus is
  looked up in the key window.
