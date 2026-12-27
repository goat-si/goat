# iOS: Pinned threads at the top of the Threads list

## Goal
Beta feedback (2026-12-26): pinned threads sit at the very top of the iOS Threads list, above Priority. A pinned
thread that is also Priority (approval, input, running, unread) shows once, in Pinned, with its status intact.
Snoozed pinned threads stay in Snoozed. Pinned keeps the host's `pinOrderKey` order. This matches the web sidebar
(`apps/web/src/sidebar/ThreadSidebarProjectsView.tsx`, the "Partition ALL non-snoozed pinned root threads" block).

## Baseline & Audit Evidence
- Baseline `8bb2f7c8a7` (origin/goat2, 2026-12-26).
- Inferred from code at baseline: `apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition.swift`
  `section(_:lift:)` returns `.priority` and `.settled` before `.pinned`, and the item emitter writes Priority first,
  then pinned rows mixed into the active block under the Threads divider.
- Inferred: the partition input is the host page plus selected, held and live rows appended after it
  (`ThreadsViewModel+Paging.swift` `computeListedThreadsWithRollups`), so listed order is not pin order.
- Observed: Android (`ThreadsListV2Partition.kt`) still places pinned under Priority at this baseline.

## Decisions
- Every non-snoozed pinned root goes to Pinned, Priority and settled ones included (web parity, coordinator contract).
- Pinned gets a "Pinned" section label (`GoatL10n .threadsPinned`, existing `ThreadListSectionLabel`). The "Threads"
  label follows Pinned or Priority when active rows or Unsent drafts follow.
- `ThreadListLifecycleSnapshot.pinOrderKeys` carries each thread's key from `LiveGoatCoreClientFrames`. The partition
  sorts Pinned by key, unkeyed after in listed order (web `sortPinnedThreadsByOrderKey`). `LayoutCacheKey` includes it.
- A first attempt put pinned rows in a top tier of `LiveGoatCoreClient.sortBrowsePageThreads`. Review round 1 showed it
  was not enough (merge order) and could push approval rows off a truncated page, so it was reverted.
- Search stays flat (no section headers), as before.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/ios-pinned-threads-top` | iOS pinned-top lane | partition, display items, tab header, lifecycle keys, tests | `72506fbe6b` code tip (2026-12-27), Ready PR on `goat2` for the v0.1.0 stack cut, not merged (merge freeze) |

## Verification Proofs
- Red on base (`8bb2f7c8a7` + `ThreadsListPinnedTopTests.swift` from `1d861238a4`), Xcode 27.0:
  `swift test --skip-build --filter ThreadsListPinnedTopTests` -> Executed 12 tests, 18 failures (11 failing cases).
- Green on `1d861238a4`: `swift build --build-tests -Xswiftc -warnings-as-errors` -> exit 0.
- Green on `1d861238a4`: focused `swift test --skip-build --filter 'ThreadsListPinnedTopTests|ThreadsListPinnedOrderKeyTests|
  ThreadsListPartitionTests|LiveBlindSpotBuild6QAFixesTests|LiveTF3ChildThreadFoldTests|WaveArchIOSThreadsSlimTests|
  Build12RealPhoneFixesTests|S8P11PendingDraftListTests|S8ThreadsEmptyHeaderTests|Build24ThreadsTopCollapseParityTests|
  JobThreadsListTests'` -> Executed 88 tests, 0 failures (1 snapshot test skipped by design).
- Green on `1d861238a4`: `xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator'
  SWIFT_TREAT_WARNINGS_AS_ERRORS=YES CODE_SIGNING_ALLOWED=NO` -> exit 0.
- `node scripts/check-native-mobile-ratchets.ts` -> ios-swift-file-lines-over-800 PASS 0 / 0.
- Independent review (gpt-6.1-terra high): round 1 P0=0 P1=2 (stale tests, pin order after merge), both fixed;
  round 2 on `d2be764e52` P0=0 P1=0.
- Native iOS workflow_dispatch run 51920685628 on `1d861238a4`: swift build (warnings as errors) passed; swift test
  Executed 7491 tests, 26 failures. One case came from this change: `ThreadsWokeQueuedTests`
  `testMarkAllReadTakesEveryUnreadPriorityRow` expected Priority's Mark all read to take a pinned unread thread.
  Decision: Mark all read takes the rows shown under Priority only; test updated in `9774b9c1e3`.
- Native iOS workflow_dispatch run 51925203666 on `9774b9c1e3`: swift build passed; Swift Testing 917 tests passed;
  XCTest Executed 7491 tests, 20 failures in 9 cases (8 QuotedReply* cases, SavedThreadsTests
  testThreadsThatTheFirstAnswerLeftOutLeaveTheSavedList). The same 9 cases fail in Native iOS runs 51917810559
  (`fix/bot-work-notice-grouping`) and 51895143718 (`pr/ios-native-build33`), so they do not come from this branch.
  Build20 outbox, Build23 URL cache, Build28 pacing, Build31 history and LiveWave2C ghost-bot cases failed in the first
  run and passed in this one (intermittent; their code paths are untouched here). The workflow skipped its iOS Simulator
  build after the test step failed; the macbookpro2 run above covers it on `1d861238a4` (`9774b9c1e3` differs only in
  tests and docs).
- NOT RUN: full local `swift test` (stalled in xctest on a loaded build Mac, interrupted). NOT RUN: Simulator UI capture
  (no PR yet; the native screenshot evidence is due when the PR opens).
- 2026-12-27 PR pass on `72506fbe6b` (Xcode 27.3, macbookpro2): `git merge-tree --write-tree origin/goat2 HEAD` clean
  on `origin/goat2` `4bd4fa0f99`. `node scripts/check-native-mobile-ratchets.ts --ios` PASS 0 / 0.
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings. A full `swift build --build-tests -Xswiftc
  -warnings-as-errors` on `5d434d8bb0` exited 0 but printed one `#ActorIsolatedCall` warning in
  `ThreadsListPinnedTopTests.testPendingInsertionGoesUnderThePinnedSection`; `72506fbe6b` runs that test on the main
  actor, and the rebuild printed 0 warnings. `swift test --skip-build --filter 'ThreadsListPinnedTopTests|ThreadsWokeQueued'`
  Executed 19 tests, 0 failures; the wider filter over every suite this branch touches Executed 97 tests, 0 failures.
  `xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
  CODE_SIGNING_ALLOWED=NO` exit 0, 0 warnings. The PR carries headless Light and Dark renders of the Threads tab.

## Open Gaps
- P2 (decided, revisit if users ask): Priority "Mark all read" and "Clear read" take only rows under Priority, so pinned
  unread rows are left alone; priority holds only watch Priority rows.
- P2: the Arrange sheet lists pins in workspace order and leaves settled pins out, while the list now shows settled pins
  in Pinned and sorts by key.
- P2: canMoveUp/canMoveDown count the visible pinned rows across machines, while `moveThread` steps through one machine's
  pins including snoozed ones (pre-existing for pinned rows).
- Android parity: Android shipped the same Pinned section in #7501 (`fb18eb91ca`).
