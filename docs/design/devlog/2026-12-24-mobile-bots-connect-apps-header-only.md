# Connect Apps only in the header of the Bots tab (iOS and Android)

## Goal

The owner asked on 2026-12-24 to keep Connect Apps ("앱 연결") only at the top of the Bots tab. The card under the bots goes away on both
phones. The plug in the header, its sign-in dot, the sheet and the row in Settings > Connectors stay.

This replaces the "lower entry" of [the Android entry](./2026-12-23-and-apps-hub-connect-apps.md) and the same card on
[iOS](./2026-12-23-ios-apps-hub-connect-apps.md).

## Baseline & Audit Evidence

Baseline `275b2702ae` (2026-12-24), observed in code and tests.

- iOS drew `ConnectAppsEntryRow` after the roster in `apps/mobile-ios/Sources/Features/Bots/Tab/BotsTabView.swift:257`.
- Android drew `ConnectAppsEntry` as the `connect-apps` item in `apps/mobile-android/app/src/main/java/si/goat/mobile/features/bots/tab/BotsScreen.kt:152`.
- One test on each platform required the second way in.
- The Android header collects the state of Connect apps itself (`WorkspaceShell.kt`), so the dot does not need the collector that was removed.

## Decisions

- The Android offline card has 16 dp above it (4 dp before). The removed card gave it that room, and iOS has 16 pt.
- An Android computer that is connected and has no bots showed only the card. It now says "No bots available yet." and offers Refresh, with the
  words iOS has in all nine languages. It waits until the roster was read, so it does not flash while bots arrive.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/mobile-bots-connect-apps-header-only` | `apps/mobile-ios`, `apps/mobile-android`, this entry | code tip `077de93908` (2026-12-24) |

## Verification Proofs

- Red first: with the new tests on the baseline code, two iOS tests and two Android tests failed because of the card. The Android test for a computer
  without bots failed on `8eac2280c0`, before the empty state.
- Android at `077de93908`: `./gradlew :app:testPreviewDebugUnitTest` ran 5,778 tests with its isolated Compose task, 0 failed, 21 skipped.
  `:app:contactSheetPreviewDebug` for the Bots classes: 17 tests, 0 failed. One of them checks that the last row clears the floating composer.
- iOS at `077de93908`: 207 focused tests, 0 failed, 1 skipped, and 878 Swift Testing tests, 0 failed. At `8eac2280c0` (same iOS app code), 6,534
  XCTest cases ran in parallel without a failure.
- NOT RUN: three iOS tests, `Build26NewTaskListInboxTests.testALinkIn*`. They wait forever for a mouse event on the Mac that ran them. The first
  was run on the baseline too and hangs there as well.
- NOT RUN: a paired simulator or emulator. The pictures are headless renders.
- Independent review (`anthropic/claude-opus-5-6`, high) of `8eac2280c0`: PASS, 0 P0/P1, 1 P2, 4 P3. The P2 was the Android page without bots. It, the stale
  comment, the iOS test gap and this entry were done afterwards in changes no reviewer has read.

## Open Gaps

- No test measures the 16 dp above the Android offline card (P3). The headless render shows it.
