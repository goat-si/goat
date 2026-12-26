# iOS destructive hit targets, Bot Chat dock budget, thread header title and copy

## Goal
Fix the verified iOS UX audit findings on `origin/goat2`: destructive controls that are easy to hit by accident
(P0-04, P0-05, P1-02, P1-05, P0-19), Bot Chat cards above the composer squeezing the feed to nothing and the question
card's typed answer hiding under the keyboard (P1-2, P1-8, P0-18), the compact thread header title cut to 66 pt on a
390 pt iPhone (P1-9), and English-only or outdated copy (P0-15, P2).

## Baseline & Audit Evidence
- Baseline: `origin/goat2` 9ec4b97e2f (2026-12-26).
- Observed on the baseline with the new regression tests (`IOSAuditSafeguardRegressionTests` plus two
  `Build26LiveVoiceWebRTCTests` cases): 12 tests, 25 failures. Queue Edit target 32 pt; Mute/End gap 0 pt on the call
  pill; compact title 66 pt for 4 actions at 390 pt; a full-swipe Stop reached the client at once; the overlay showed
  "Close Live Voice" during a call; the Korean steer label read "방향 전환 · 읽기 전"; the QR HTTPS refusal had no catalog
  entry; source scans found destructive swipe roles, per-dock caps and English literals.
- Inferred from code: `ThreadHeaderLayout.titleWidth` reserved 100 pt plus 56 pt per action
  (`ThreadHeaderToolbar.swift:320-323` at 9ec4b97e2f) while the drawn cluster uses 34 pt slots 2 pt apart.

## Decisions
- Queue strip and bot queued tray rows keep one 44 pt action (Steer now, Retry or Edit); Edit, Move up/down and Delete
  move into a 44 pt More menu with Delete last below a divider; Delete asks first and says attached files go too.
- Thread row Stop (full swipe and long-press menu) asks in a confirmation dialog; swipe buttons that ask first carry no
  destructive role, so SwiftUI does not collapse the row before the answer. The pending-draft list alert already asked.
- The Live Voice overlay header x minimizes during a call (the separate chevron is gone); only the dock's labelled End
  hangs up. Captions follow new lines only while the reader is at the end; only the reader's own scroll changes that.
- Hub Remove, Live Voice key Remove and Account Revoke all use the existing `SettingsConfirm` request/confirm pattern.
- Bot Chat cards above the composer share one scroll capped at 45% of the measured column (minimum 120 pt).
- Header title width comes from the drawn cluster; items fold into the ••• menu (Git, then Files, then Terminal) when the
  title would drop below 120 pt, following Android `splitThreadHeaderPillActions`. `ThreadDetailView.swift` belongs to
  another lane and stays untouched, so the cluster reads its window width itself.
- `Build32BotFeedGuardTests` allowlists `GoatBotSharedDock.swift`: it scrolls only its own card scroll.
- Old assertions updated because the brief asked for the new behavior: `Build23ThreadDetailSteerSyncTests` (Korean steer
  copy) and `ThreadChromeLogicTests.testCompactTitleLeavesSpaceForBackAndFourActions` (56 pt rule).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ios-hitboxes-botdock-header-and-copy` | iOS audit lane | apps/mobile-ios | code at ec40009add, this entry on top (2026-12-26), not merged |

## Verification Proofs
Observed on this machine (macOS, Xcode toolchain, SwiftPM without the vendored Rust client core):
- Red first on 9ec4b97e2f (fix sources and catalog stashed, new regression tests kept):
  `swift test --filter 'IOSAuditSafeguardRegressionTests|Build26LiveVoiceWebRTCTests/testTheOverlayCloseButtonMinimizesARunningCall|Build26LiveVoiceWebRTCTests/testThePillKeepsMuteAndEndApart'`
  -> 12 tests, 25 failures, each for the audited reason.
- On ec40009add: `swift build --build-tests` -> exit 0, no warnings in touched files.
- On ec40009add: focused `swift test --skip-build --filter 'Build32BotFeedGuardTests|IOSAuditSafeguard|Build26LiveVoiceWebRTCTests/testTheOverlay…|Build26LiveVoiceWebRTCTests/testThePill…|Build28ConfirmDialogTests|Build23ThreadDetailSteerSyncTests|ThreadChromeLogicTests'`
  -> 113 tests, 0 failures.
- On a86007a011: full `swift test --skip-build --skip Build32LiveVoiceUnmuteTests` -> 7510 tests, 98 skipped, 29 assertion
  failures in 12 test cases: `Build19HapticsOverridesDriversTests` (same 7 failures reproduced on a clean 9ec4b97e2f build),
  `QuotedReply*`, `SavedThreadsTests`, `Wave12DCoordinatorTests` (reported by the coordinator as known baseline failures:
  #7478 fixture mismatch and the missing Rust client core). The guard failure from that run was fixed in ec40009add and
  rerun green in the focused set above.
- On ec40009add: `xcodebuild build -quiet -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'` -> exit 0.
- `node scripts/check-native-mobile-ratchets.ts --ios` -> PASS (0 / 0 Swift files at or over 800 lines).
- Independent review (Codex gpt-6.1-terra, high): round 1 FAIL (P1 withdrawn in round 2: optional `var` defaults to nil;
  P2 caption follow fixed in a86007a011); round 2 PASS, its P2 on guard breadth fixed in ec40009add.

NOT RUN: `Build32LiveVoiceUnmuteTests` (WebKit microphone capture hung on this host; the class does not touch changed code).
NOT RUN: Simulator or device pass with Phone Use, VoiceOver, Dynamic Type and keyboard checks of the question card.
NOT RUN: Light/Dark screenshot upload (`scripts/pr-evidence-upload.sh`); no PR was opened.
NOT RUN: CI opt-in jobs (`ci:mobile`) on the pushed head.
NOT RUN: repo-wide `pnpm check:ratchets` (needs node_modules; only the iOS ratchet covers these files).

## Open Gaps
- P3: Android scales its header title budget with font scale and supports overflow-only actions; iOS uses fixed widths.
- The 6 pt Liquid Glass inset and the 120 pt minimum title are inferred, not measured on a device.
