# Menu commands without opening a menu, and control state in app reads

app.menu([...]) on macOS always went through the desktop driver. For an app in the background the driver sent
key-window records and validation keys, and for a disabled item it advised bringing the app forward. App reads did not
say whether a switch or checkbox was on. Menu commands now run by pressing the closed menu item, a disabled item is
refused by name without that advice, and reads mark the state.

Base: goat2 at f3d262c8ad.

## Evidence it started from

Observed on 2026-12-24 with a small AppKit test app behind Finder and the pinned driver 0.79.2-goat.4:

- AXPress on an item of a closed menu ran the command. No menu window appeared and the front app did not change.
- The driver refused a disabled item with background_unavailable, dispatch validation_posted, and a next step that names
  bring_to_front.
- The driver's elements carry a toggle's state, and its text does not. After a checkbox was turned off, a read against
  the earlier snapshot answered "no change".
- With an open sheet the app's focused window is the sheet. With a modal alert it is the alert.

## What changed

- **Helper.** `pressClosedMenuItem` (feature `closedMenuPress`, `AXClosedMenu.swift`) finds the path in the closed menus and presses the
  item. It presses only while the requested window is both the focused and the main window, reads title, enabled state
  and window again right before the press, and answers pressed, unverifiable, disabled or handoff.
- **Host.** `engine/closed_menu.rs` asks the helper after every check that driver input passes. The driver runs only when
  nothing was pressed, and stop, pause and clipboard ownership are checked again first. A request without an answer is
  unknown_outcome and starts no second route.
- **menu_item_disabled.** Returned when the app is in front and the item stays disabled on a second read, or when the
  driver, after validating the menu of a background app, refuses it too. The next step keeps the agent out of the
  foreground.
- **Reads.** Lines end with [on] or [off] for switches, checkboxes and toggle buttons, and [selected] for rows, tabs and
  radio buttons. A window with toggles or tabs is read whole and compared by the host, because the driver's own diff
  misses their changes. It does report a changed row selection.
- **Label rules.** The paste, copy and send rules compare composed text without invisible characters around it. A
  decomposed or padded "Paste" passed them before.
- **Helper errors.** The host keeps the helper's error code. It was dropped, so app.selectOption reported an unknown
  outcome for a request the helper had refused untouched.

## Decisions

- The helper does not refuse a disabled item of a background app on its own. macOS disables some items until the menu is
  validated, the driver validates without activating the app, and it can save a document whose Save is disabled.
- An app without a window keeps the driver's route: nothing would show whose document a command acts on.
- The driver gets the path as the caller wrote it. File names in a Window menu can be decomposed, and it matches exactly.
- A mixed checkbox, or one whose fields disagree, gets no mark.

## Proof

- Two plan audits (five and one blockers, all folded into the plan) and a code review without P0 or P1.
- The helper's unit checks, the touched crates' suites, and a live run of `AXClosedMenu.swift` on the test app: pressed in
  the background and in front with no menu window, disabled in both, and a second window, a sheet and a modal alert
  handed off without a press.
- Two goat2-host-screen tests fail on the build Mac and do not come from this change. The upload-roots test compares a
  path under the /var link with its real path, and passes when TMPDIR is the real path. The browser picture test runs
  into its 60 s cell limit, and does so with the base prelude.js too.
- NOT RUN: the request inside a signed helper. An ad hoc build refuses to start without its launcher's team.
- NOT RUN: a menu command on Windows or Linux. Their route did not change.

## Open

- Windows and Linux menus keep the driver's route and codes.
- A helper without the feature, or an item the helper hands over for another reason, still shows the driver's code.
