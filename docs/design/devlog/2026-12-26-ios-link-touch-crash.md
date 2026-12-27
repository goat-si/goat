# iOS: the app ended when a finger touched a link with an icon

Base `goat2` @ `33c5219cd40`, merged with `a93184962f`. Branch `fix/ios-link-tap-crash-p0`. Class C2, P0 (native iOS only).

## Cause

Reported 2026-12-26 with crash logs from iOS 27.3: `SIGABRT` in both the native and the production app after a touch on a GitHub link in a message.

- The icon in front of a link is an `NSTextAttachment`, and its character also had the `.link` attribute of the words behind it.
- When a finger lifts a link, UIKit (`_UITextStorageDraggableGeometry draggableObjectsForTextRange:`) copies the text of the link and deletes
  the range of each attachment and of each link from it. With an icon inside the link the ranges overlap, the second deletion reaches past the
  end, and `NSMutableRLEArray` raises an `NSRangeException`.
- Observed on the Simulator: lifting the words of such a link raises it. Lifting the icon itself, or a selection across the link, does not.

## Decisions

- No attachment has `.link`. `LinkIconTextAttachment` keeps the address, and both text view delegates open it and show its menu.
- Text that is only read has no text drag (`stopTextDrag`). This is a second safeguard, and the React Native app did the same. Dragging a selection
  from a message into another app, as on an iPad, no longer works. Selection, Copy, link taps and link menus are unchanged.
- The icon of a web or artifact link has a menu of our own (Open, Copy link), because UIKit's menu for an attachment is about the image. The words
  keep the system's link menu.
- The narrow space in front of a file icon is no longer part of the link. Alone there, it was a second, empty link to VoiceOver.
- The other link paths (`InAppWebLinkOpener`, `GoatAppLinkOpener`, `GoatDeepLink`, `ThreadForgeLinks`, `GoatBotForgeLinks`, the markdown
  renderers) were read for a second crash. None was found, and they are unchanged.

## Proof

App code at `681ce196b01`, on the iOS 27.3 Simulator unless noted.

- Before the fix, `Build34LinkTapCrashTests` fails with the `NSRangeException` for a reply, a paragraph and a table cell. A small app with the old
  renderer ends at the first long touch on the link, with the frames of the reported crash. With the fix the same touch opens the link menu.
- Real touches on the fixed renderer: taps on the icons and words of links to a file and a thread open them, long touches on the GitHub, file and
  thread icons open their menus, and a long touch on plain words selects them.
- 17 affected Simulator suites: 220 of 221 pass, among them all 12 new tests. `Build32InlineSelectionTests.testALongSelectionIsQuotedInFull` fails, and
  fails the same way on plain `goat2` @ `a93184962f`. The checkout has no Rust client core, and the fallback for quotes adds no ellipsis.
- `swift build --build-tests -Xswiftc -warnings-as-errors` and the iOS Simulator build with warnings as errors: exit 0.
- macOS `swift test`: 7474 XCTest run, 98 skipped, 9 tests fail (8 in `QuotedReply*`, 1 in `SavedThreadsTests`). The same 9 fail on plain
  `goat2` @ `a93184962f`. 917 Swift Testing tests pass.
- `check-native-mobile-ratchets` and `check-discipline`: exit 0.
- Independent review of `ec918e3e116`: PASS, 0 P0, 0 P1, 0 P2, 4 P3. Two P3 are fixed (the menu symbol of an artifact, secure coding in a test).

NOT RUN: `Build26NewTaskListInboxTests/testALinkIn*` on macOS. They hang in an AppKit mouse click on the build machine.
`testALinkInADecisionOpensItsThread` hangs the same way on `33c5219cd40`.
NOT RUN: a physical iPhone, a build with the Rust client core, a review of the changes after `ec918e3e116`.

## Open

- No automated test sends a real touch. The tests call UIKit's drag delegate and the text view delegates directly.
