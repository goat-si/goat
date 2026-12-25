# iOS Build 32, lane 9: the bottom tabs disappear when the phone turns

## Goal

Bots, Threads, Inbox and Library stay at the bottom of the iPhone when it turns to landscape and back, on every tab and after coming back
from a page. While someone types on a tab, they still make room for the keyboard.

## Baseline & Audit Evidence

Base 9c54699583. JUN reported it on 2026-12-25 on an iPhone with Build 31: turn to landscape, then back to portrait, and the four tabs are gone.

Observed on the unchanged code, iOS 27.3 Simulator, iPhone with a 402 x 874 screen, in an app whose scene really turns:

- Open a page with a text field, turn to landscape, go back: four tabs. Turn to portrait: none, and they do not return.
- Once the keyboard has been used, it no longer matters which tab shows: the first turn removes the tabs.
- The keyboard is down at that moment and nothing has the focus. UIKit still posts `keyboardWillShow` and `keyboardDidShow` during the turn, and
  no `keyboardDidHide` after them.

| Keyboard | Screen | End frame of the show |
|---|---|---|
| down | landscape | (0, 402, 874, 0) |
| down | portrait | (0, 874, 402, 0) |
| down | portrait, now and then | (0, 402, 402, 224) or (0, 402, 402, 328), a hidden keyboard's old landscape position |
| up | portrait | (0, 546, 402, 328) |
| up | landscape | (0, 178, 874, 224) |

**Cause:** `WorkspaceKeyboardState.handle` (`apps/mobile-ios/Sources/Navigation/WorkspaceShellLayout.swift:53-60` on 9c54699583) counted every
show as a keyboard on the screen, and `WorkspaceDockBar` (`WorkspaceShellView.swift:229-236`) draws the dock only without a keyboard. So the
whole dock left, with its composer pill, until the next real hide or a trip to the background. The code is as old as Build 8 (#6898).

Other layers that were checked:

| Layer | Finding |
|---|---|
| `WorkspaceTabRowLayout` (Build 31), `WorkspaceTabStrip`, `WorkspaceMuseDock`, the glass | not the cause. With the dock drawn, the four tabs have equal widths and 48 pt height in both orientations |
| `WorkspaceShellLayout.resolve` | an iPhone keeps `phoneDock` in landscape, as splitting needs a height of 600 pt |
| `WorkspacePadShell` | its bar does not look at the keyboard, so this fault cannot reach it |
| Other bars with four items at the bottom | none found in `apps/mobile-ios` |

## Decisions

- A show counts only when its end frame is on the screen and reaches the bottom edge. A height above zero is not enough, and neither is touching
  the screen: the old landscape position above has both.
- Something that takes typing must have the focus as well. On a very small screen the old position can reach the bottom edge: about 320 + 253 =
  573 pt on the 568 pt of an iPhone SE with Display Zoom. In every false show during a turn that was logged with its focus, nothing had it.
- `keyboardDidHide` and going to the background work as before. The state changes only when the answer changes.
- The listeners stay in `WorkspaceDockBar`, so the keyboard still does not evaluate `WorkspaceShellView` or the tabs.

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_ios_b32_l9_rotation_bottom_dock_fix` | iOS Build 32, lane 9 | this entry | 9c54699583 |

## Verification Proofs

The production code is final at b015c34c19. Later commits change tests and this entry only.

| Check | Result |
|---|---|
| Rotation tests on the unchanged code | the three tests for the lost tabs fail, on real turns and on the recorded notifications. The checks that the tabs leave for a real keyboard pass, as they should |
| Real app (`GOAT2Native`, Debug, preview data) without the fix, the whole Simulator turned by XCUITest | open the keyboard in a bot chat or in the Bots search, go back, turn: 0 of 4 tabs in both orientations. The flows without the keyboard keep them |
| Real app with the fix, 12 flows and one long flow | 104 of 104 checks |
| iPhone 18 Pro Max, whose width class goes compact, regular, compact | without the fix 9 of 11 checks fail, with it 62 of 62 pass, and the hosted rotation tests pass |
| Real app on the iPad, turned on all five tabs | 75 of 75 checks, with the first version of the fix. The iPad shell is not changed |
| Rotation tests and keyboard state tests in a host app, final version | 5 of 5 runs, 12 tests each, the iPad test skipped. The iPad test passes on the iPad |
| Prefer Cross-Fade Transitions on, with the first version of the fix | genuine shows keep a full frame, and the tabs stay away while typing |
| Shell, tab, polish and keyboard suites on the Simulator, without a host app | 66 tests, 5 skipped, 2 failures that the base has too (below) |
| `swift build --build-tests` | 0 warnings |
| `swift test` on a Mac, at b015c34c19 | 6,880 XCTest, 92 skipped, 0 failures. 904 Swift Testing passed. The three link tests of `Build26NewTaskListInboxTests` that wait for a mouse-up are left out |
| `check-native-mobile-ratchets.ts`, `check-discipline.ts` | 0 files over the limit, 0 findings |
| Independent review, Claude Opus 5.6, high, reading only, two rounds | PASS at 586d80c6a1 and at b015c34c19, 0 P0, 0 P1. The test changes after it were not reviewed |

The two failures of the base: `S1ShellAccessibilityTests.testAccountPopoverRowsAreReachable` looks for "Close account menu", which no source has, and
`S8P11ColumnKeyboardIOSTests.testOpeningTheSlashMenuDoesNotMakeTheComposerTaller` is recorded in `2026-12-24-ios-b30-l4-scroll-composer-jitter.md`.

Two results that misled for a while:

- The real app without the fix first seemed to pass. `xcodebuild` had put the app from its build folder on the Simulator, which was the fixed one.
  The runs above compare the hash of the installed app before and after.
- One of the five repeats failed once. The test read the tabs before the shell was drawn, so it saw none, and then saw them appear before the
  keyboard. It now waits for the tabs and for the keyboard first.

Limits of the tests:

- CI does not build or run `WorkspaceDockRotationTests`, as it needs iOS. Its real turns also need a host app with a scene and skip in the package
  runner. The host app and the XCUITest flows were scratch projects and are not in the repository. CI runs `WorkspaceKeyboardStateTests`.

NOT RUN: a phone. JUN's iPhone has not been tried with this change.
NOT RUN: iOS 18 to 26, Display Zoom, a third-party keyboard, a hardware keyboard, the Release configuration, the opt-in CI jobs, TestFlight.
NOT RUN: the thread composer without the fix. Its flow first looked for a thread that the preview data does not have.
NOT RUN: Light and Dark evidence for a pull request.

## Open Gaps

- `TerminalView` (`apps/mobile-ios/Sources/Features/DevTools/Terminal/TerminalView.swift:95-100`) also takes every `keyboardWillShow` as a keyboard. Read
  in the code only: after a turn with the keyboard down its key bar may show without a keyboard. It is outside this lane.
- Selected text that cannot be edited also takes the focus as a text view. On that small screen, turning the phone with such a selection could
  still hide the tabs. Found by reading in the review.
- The focus is looked up in the key window. If the floating voice call becomes the key window while the keyboard stays up, the tabs could show
  above the keyboard until the next show. Found by reading in the review.
- `ChatKeyboardDismissSupport.swift` and `GoatKeyboardCommandsHost.swift` have private lookups of the focus too. One shared helper could replace
  the three. Both files are outside this lane.
