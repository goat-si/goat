# iOS Thread Detail: one status pill above the composer

Opened 2026-12-26. Branch `fix/ios-unified-bottom-status-pill`, base `eaf226a1ed` (goat2).

## Problem (reported)

JUN, on a real iPhone, 2026-12-26: three bars stacked above the Thread Detail composer, about 180 pt together.

1. The floating band's browser segment `[globe] 탭 1개 열림` (`ThreadFloatingControlBand` with `SubagentFloatingCapsuleView`).
2. The computer use strip `컴퓨터 조작 중 / 긴급 중지` (`ThreadComputerUseStopStrip`, mounted in the pending slot by `ThreadRunStopBannerView`).
3. The status line `백그라운드 작업 1개` (`ThreadStatusLineMount`).

The top-trailing browser card is `ThreadLiveBrowserFloatMount` (`LiveBrowserFloatOverlay`), a separate live thumbnail.

## Decisions

- The status line is the one pill. `ThreadStatusLine.Facts` gained computer use (active or stopped), browser tabs and devices.
  Order: computer use, goal, agents, background work, persistence, tabs, devices. Words that do not fit are cut at the end.
- While computer use is active the pill's trailing action is Emergency stop (`ThreadStatusLine.Stop.computerUse`), always in
  the danger ink, with its progress and failure shown on the pill. The agents and tasks Stop stays in the sheet then.
- The band keeps only scroll-to-end (`ThreadFloatingControlLogic.bandState`).
- `ThreadStatusSheet` lists computer use with Emergency stop, goal, persistence, agents, background work, and one row each
  for the browser and devices that opens their live view (`ThreadStatusSheet.sections`).
- Coordinator additions (chrome audit): Force stop (`ThreadRunStopBannerView`) moved from the capped, scrolling pending slot
  to the composer slot above the pill. The pill stays beside an open approval or question.
- Review P2 (fixed forward): live views stay on the pill where the band showed them (draft devices, loading, provider sub-agents).
- Bot Chat (`GoatBotChatView`) has one live status footer and no browser or computer use strip, so it is unchanged.
- The browser card's close button closes the tab on the computer (RN parity). Making it minimize into the pill is left to a
  follow-up lane, as the coordinator asked.

## Commits

- `bee7894ceb` one pill, Emergency stop on it, Force stop pinned, pill beside requests.
- `2cd4b8f751` opt-in Korean pictures of the pill (`GOAT_SNAPSHOT_DIR`).
- `30fc2218a2` live views stay on the pill where the band showed them.

## Proof (observed 2026-12-26)

- Fail-before on the base sources: the strip, band, Force stop and approval checks of
  `UnifiedBottomStatusPillTests` failed (4 tests); the live-view check failed before `30fc2218a2`.
- `swift build --build-tests` in `apps/mobile-ios`: exit 0, no warnings.
- Focused `swift test` (status line, sheet, band, floating control, composer and stop suites): 336 tests, 0 failures, 2 skipped picture writers.
- Simulator (GOAT Dev iPhone, `xcodebuild test` through `with-sim-lock.sh`): `Build27StatusScreenTests` (incl.
  `testAnApprovalStaysReachableWithEveryBarOpen`), `Build27StatusLineTests`, `UnifiedBottomStatusPillTests`: 24 tests, 0 failures.
- Full `swift test` (macOS) skipping `Build32LiveVoiceUnmuteTests` (hangs on the audio session): 7497 tests, 30 assertion
  failures in 12 tests of 7 classes (QuotedReply*, SavedThreads, Wave12DCoordinator, Build19 haptics bootstrap, Build29 catalog);
  the same 30 failures on the base sources.
- `node scripts/check-native-mobile-ratchets.ts --ios`: PASS.
- Review (gpt-6.1-terra, high): GO-WITH-FIXES, 0 P0 / 0 P1 / 1 P2 (fixed in `30fc2218a2`).

NOT RUN: live paired-host simulator or device pass of a real computer use run, VoiceOver pass, CI on the branch, PR and PR screenshot upload.
