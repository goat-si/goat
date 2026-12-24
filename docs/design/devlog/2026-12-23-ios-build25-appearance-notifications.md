# iOS Build 25, lane I1: appearance and notifications

Base: `489e0e1c2d`. Findings from Audit 2524: AP-01, AP-02, AP-06, AP-08, AP-15, AS-05.

## What changed

- **AP-01.** Opening Settings > Appearance no longer writes the computer's mode or theme into the phone's preferences.
  `LiveHostAppearanceService` only reports the computer's look now.
- **AP-02.** The app root follows the active computer's appearance (`read_appearance`, then every `appearance_updated`
  push) and draws in its custom colors while "Sync computer theme" is on. The colors sit over the phone's own choice,
  which shows again when sync is turned off. The mapping follows Android's `customThemeTokens`: unsafe values are
  refused and text that cannot be read on the theme's surfaces falls back.
- **AP-06.** "Bot alerts on this device" is checked before an alert is claimed or shown. It reads the saved document
  itself, because alerts arrive off the main actor and can come before the app has loaded its preferences.
- **AP-08.** The app asks for notification permission once, the first time a paired computer is connected with the app
  in front and bot alerts on.
- **AP-15.** The start-up restore existed but ran before the preferences had loaded, saw no saved choice and stopped.
  It now waits for them.
- **AS-05.** A banner offers Keep and Undo while an agent's theme is under review, with the seconds left. A refused
  answer stays in the banner with its reason.

## Decisions

- A custom theme on the computer applies over a theme picked on the phone, as on RN and Android. A built-in theme on the
  computer applies only while no theme was ever picked on this phone.
- The review window is counted from the banner's arrival when the two clocks disagree by more than the window.
- Preferences that the old fault already overwrote cannot be told apart from a person's choice, so they stay as they are.
- `LiveTF5GPreviewsQrSettingsVoiceTests` asserted the AP-01 fault. The coordinator approved changing those two
  assertions.
- The banner needed four new entries in `Localizable.xcstrings`, a shared file. The coordinator approved them. The nine
  translations are the ones Web uses, and no existing entry changed.

- A theme whose own surfaces are so far apart that no text can be read on all of them gets the stock surfaces.
  A strong border alone never does that. The rows made from it take less of it instead.

## Left out

- "Bot alerts on this device" covers alerts that arrive while GOAT is running, which is what its subtitle says and what
  RN does. Remote push from a computer with a push gateway is not stopped by it. That needs the push registration, which
  is outside this lane.
- The banner is drawn by the app root, so an open sheet covers it.
- The notification card on the pairing screen (the second half of AP-08) belongs to lane I8.
- RN keeps the last computer look on disk for the first frame. iOS keeps it in memory, so a cold start draws the phone's
  own theme until the computer answers.

## Proof

- Before the fix, on the base's sources: the AP-01, AP-02, AP-06, AP-15 and AS-05 tests failed. The AP-08 test needs a
  new way to pass in the notification center, so it was shown failing with only the root's wiring disconnected.
- The AP-06 test flips the switch in the settings model and counts delivered alerts. The AP-02 and AS-05 tests host the
  real app root in a window, read its pixels and click the buttons.
- swift build --build-tests with warnings as errors: 0 errors, 0 warnings. swift test: XCTest 5,120 run, 85 skipped,
  0 failures. Swift Testing 867 passed. Build25AppearanceNotifTests: 20, and 10
  repeats on the final code without a failure (30 on a9e246a438).
- GOAT2Native Debug Simulator build (arm64): passes with a prebuilt Rust core from a Build 23 worktree, older than this
  branch. File lines 0/0, discipline 0.
- Independent review, round 1 on aee3e22c40: failed on a flaky Keep and Undo test. It also found a crash on hex digits
  outside ASCII, unreadable text on conflicting surfaces, and answer state shared between computers. All are fixed, each
  code fault with a test that failed first.
- Independent review, round 2 on a9e246a438: passed with no P0 or P1. Its one new P2, a strong border costing a theme its
  own surfaces, was fixed afterwards with a test that failed first. That last commit had no further review.

NOT RUN: a real or simulated phone paired to a live computer, and the system permission prompt on iOS, and real push delivery.
