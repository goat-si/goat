# 2026-12-19 — Wave 12F2 Android: Settings list and GOAT Bot reach the app

## Goal

Wire the Wave 12F Settings list, its pages and the GOAT Bot chat into the Android navigator, and close the lane's
RN parity rows from passes 3, 4 and 5 (`apps/mobile/src/**` on `origin/goat2` is the truth; the iOS native trunk
sets the look).

## Baseline

- Branch `goat2_wave12f2_android_settings_bot_wiring`, started on `origin/goat2_native_android_trunk` `5454b173fcd`,
  trunk merged again at `68a463f0a35` and `b592a305e5b` (lanes A4, A5, A10, A13).
- Rows: N2-09, N2-10, N3-01 to N3-16, U4-05, U4-16, U4-18, U4-19, U4-21, U4-23, U4-30, U7-22 to U7-24, P3-C routes,
  N5-303 to N5-308, N6-301 to N6-303, the Settings side of N6-105, and the owner's U4-24 exception (no app-update
  rows in About).

## Decisions

- Settings opens from the account menu (lane A1); the list is `GoatRouteName.Settings`, every page its own route,
  pushed through `GoatNavigator`. Rows whose screen is not registered are hidden (`navigator.canDraw`).
- Lane 12G owns `SettingsDecisionInbox` and `SettingsProjectOverview` (N5-304); this branch does not register them.
- Host calls stay on `SettingsSuiteService` and `GoatBotFullService` with not-attached defaults and Preview data;
  the live binding is the live-client lane's.
- Diagnostics reads the crash log on the device (`ApplicationExitInfo`, API 30+); Thread streams stay hidden until
  Android has a stream store. Open source licenses read a bundled manifest generated from the production runtime
  classpath (`apps/mobile-android/scripts/generate-third-party-licenses.py`).
- Appearance's color scheme and themes read and write `AppPreferences`, which `MainActivity` themes from; one
  theme id serves light and dark until `AppPreferences` has both fields (N6-105, lane A13).
- The Settings list shows a header Back until the navigation host draws the workspace dock over it
  (`LocalSettingsWorkspaceDock`, hook for lane A1).

## Review

- Plan audit (Codex `gpt-6.1-terra` xhigh): round 1 FAIL (six blockers), round 2 FAIL (bot identity, amended in the
  plan); the review cap was reached before a passing round.
- Code review (Codex `gpt-6.1-terra` xhigh): round 1 FAIL with four P1s (live services, stale scheduled-task loads,
  Take Photo dropped the photo, a finished send cleared newly staged attachments). Round 2: live services are a
  hand-off, camera and attachments closed, the scheduled-task finding stayed open for the system Back path; fixed
  after round 2 with red-first tests (no third round, by the two-round rule).

## Verification

- `:app:testDebugUnitTest :app:assembleDebug` at the round-1 head: 772 tests per flavor (dev, preview,
  production), 0 failures, 1 skipped; contact sheet 9 of 9; all three flavors assembled. The final head is re-run
  before READY.
- Red-first logs for the review fixes: 2 of 2 failed before each fix, then green.
- NOT RUN: emulator or device (no emulator on this machine), live host, camera capture, biometric prompt.
