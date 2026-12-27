# iOS UX batch 2026-12-26: four review-passed branches on one branch

Opened 2026-12-26. Branch `feat/ios-ux-batch-20261226`, base `7621d07a06` (goat2).

## Goal

Land four separately built and reviewed iOS UX branches as one Draft PR, verified together, with a review of how they
interact when all four run in the same app.

## Branches merged (observed, `git merge --no-ff`, no conflicts)

| Branch | Tip | Devlog |
|---|---|---|
| `fix/ios-unified-bottom-status-pill` | `e7e89865a7` | [entry](./2026-12-26-ios-unified-bottom-status-pill.md) |
| `fix/ios-composer-photo-preview` | `91335d7409` | in the branch's PR notes |
| `fix/ios-media-zoom-pip-and-gestures` | `c5ae4d01d5` | [entry](./2026-12-26-ios-p0-media-zoom-pip-gestures.md) |
| `fix/ios-hitboxes-botdock-header-and-copy` | `3aa48df831` | [entry](./2026-12-26-ios-hitboxes-botdock-header-copy.md) |

No file is changed by more than one branch. After the merges, each of the 84 changed files is byte-identical to its
source branch (`git diff --quiet origin/<branch> HEAD -- <file>` for every file of every branch), so nothing was dropped.
`fix/ios-pinned-threads-top` stays out: it overlaps `ThreadsTabView.swift` with an open design PR.

## Fix made during integration

`d44c090ef5`: two tests from the hitboxes branch (`IOSAuditSafeguardLogicTests.testFiveTallCardsLeaveTheFeedRoom`,
`IOSAuditSafeguardRegressionTests.testQueuedMessageEditIsAFullTouchTargetAndDeleteIsNotOnTheRow`) called the
macOS-only `Build25Screen` harness unguarded, so the test target did not compile for the iOS Simulator. They are now
under `#if os(macOS)` like the other `Build25Screen` callers. CI's `swift test` runs on macOS and never saw this.

## Cross-branch review (codex gpt-6.1-terra, high, read-only, at `b529db2a98`)

Verdict PASS, no P0/P1. One P2, fixed forward later: the Bot Chat card cap (`GoatBotSharedDock`, 45% of the column) is
computed apart from the composer, and the staged-attachment strip lives inside the composer
(`apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotChatView.swift:220`,
`apps/mobile-ios/Sources/Features/Bots/Chat/GoatBotComposerViews.swift:189`). With a staged photo, several cards and the
keyboard open the feed can get very short. Inferred from code; not observed on a device.

## Verification (observed at `d44c090ef5`)

- `node scripts/check-native-mobile-ratchets.ts --ios`: PASS, 0 / 0 Swift files over 800 lines.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0, 0 warnings.
- Focused `swift test --skip-build --filter` over the four branches' suites (13 suites): 125 tests, 0 failures, 2 skipped
  (snapshot writers that need `GOAT_SNAPSHOT_DIR`).
- `xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'` with
  `SWIFT_TREAT_WARNINGS_AS_ERRORS=YES` (at `b529db2a98`, production sources unchanged since): exit 0, 0 warnings.
- `xcodebuild test` on the shared GOAT Dev iPhone under `with-sim-lock.sh`, `ComposerAttachmentPreviewTests`,
  `IOSP0AuditFixTests`, `IOSAuditSafeguardRegressionTests`: 28 tests, 0 failures.
- Full `swift test --skip-build --skip Build26NewTaskListInboxTests`: 7519 tests, 99 skipped, 11 failing test cases, all
  in the known baseline suites without a built Rust client core (`QuotedReply*`, `SavedThreadsTests`) or fixed in a
  pending PR (`Build19HapticsOverridesDriversTests`, `Wave12DCoordinatorTests`).
- `Build26NewTaskListInboxTests.testALinkInADecisionOpensItsThread` hangs in `Build24Window.click` waiting for an
  AppKit event on this build Mac. It hangs the same way on `7621d07a06` without the batch, so it is skipped above.

NOT RUN at that commit (see the follow-up below): real Rust client-core `.xcframework` build, `Release --simulator` boot and TestFlight (coordinator, on another Mac).
NOT RUN at that commit (see the follow-up below): paired Simulator E2E screenshots for the PR evidence check (needs the app build with the Rust core).

## Follow-up 2026-12-27: defects found with the real Rust core on iOS 27.0

A paired run of `c858b239ee` on the shared 402 pt phone showed that iOS had replaced the thread header's four buttons
with its own "More" button. Terminal, Files and Git were missing from its menu, and the title was cut short beside empty space.

- **Cause 1:** `ThreadHeaderCompactBudget` planned exactly 402 pt, but iOS drew 12 pt more (12 pt gaps on both sides of
  the title, 38 pt menus where 34 pt was planned, and the glass). Each slot now has one fixed width, and the plan uses the
  measured numbers.
- **Cause 2:** the buttons read the window's width only after iOS had measured them. On a 320 pt window the bar collapsed
  first and stayed collapsed. The title and the buttons now share one width, read from the window before the first layout.
- **Result:** four buttons from 375 pt up, with a 146 pt title at 402 pt. At 320 pt, Files and Git are labelled rows in
  our own menu.
- **Test:** `ThreadHeaderRenderedBarTests` measures a real navigation bar at nine widths and while resizing. It fails
  with either cause put back.
- **Browser card:** its label had no backing and nearly vanished on a page of its own colour. It now sits on a band of
  the card's colour. `BrowserFloatLabelTests` reads the pixels, and failed on the old card.
- **Repo Hygiene:** `IOSP0AuditFixTests` uses the shared `waitUntilPolled` in place of its own sleep loop.
- **`SavedThreadsTests`:** it also failed once in three extra Simulator runs with the real Rust core, so a missing core
  does not fully explain it. Cause unconfirmed.

Verification, with the Rust core built at `c858b239ee` (no Rust change since):

- Five required Simulator suites: 57 tests, 0 failures. With the related header and browser suites: 122 tests, 0 failures.
- `GOAT2Native` Release on the Simulator: alive after 30 s in Light and in Dark.
- `swift build --build-tests -Xswiftc -warnings-as-errors` on macOS: exit 0, 0 warnings. iOS 800-line ratchet: 0 / 0.

NOT RUN: paired Light and Dark screenshots of the fixed screens. Phone control was under an emergency stop, which a
person has to lift. NOT RUN: the full macOS suite on this commit, and TestFlight.
