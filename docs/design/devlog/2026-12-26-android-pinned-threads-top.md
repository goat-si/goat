# Android: pinned threads at the top of the Threads list

## Goal
Beta feedback (2026-12-26): "스레드 -> 고정된 스레드가 상단에 위치했으면 좋겠습니다 하단에있어요". On Android the pinned
threads must stand at the very top of the Threads list, above Priority, as the web sidebar shows them.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `8bb2f7c8a7`.
- Observed (code reading at baseline):
  `apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/list/ThreadsListV2Partition.kt`
  emitted the bots fold, then the Priority header and rows, then the Threads divider, drafts, pinned rows and the
  other active rows. A pinned thread that needed approval, ran or was unread went to Priority (sorted by rank, not
  by `pinOrderKey`), and a settled pinned thread went to the Settled shelf.
- Web contract (code reading): `apps/web/src/sidebar/sidebarPartitionCache.ts` (`sectionOf`) puts every pinned
  thread that is not snoozed in Pinned, above Priority, and keeps its live rank only for badges.
- Observed: the 10 new tests in `ThreadsListPinnedTopTest` all failed on the baseline code (commit `18f7947860`),
  each on the expected ordering assertion.

## Decisions
- Pinned threads that are not snoozed always go to a top Pinned section with its own header
  (`ThreadListV2Entry.PinnedHeader`, label `R.string.threads_pinned`, drawn with `GoatListSectionHeader`). This
  includes pinned threads that need you, run, are unread or settled. Each is listed once, and its row keeps its
  status, unread state and pin glyph. Coordinator brief and web parity.
- Snoozed pinned threads stay in the Snoozed shelf (coordinator brief).
- Pinned order is unchanged: `pinnedThreadOrder` (`pinOrderKey` first, unkeyed pins newest first). Move up and down
  now apply to every pinned row, which matches `moveThread` in `LiveInboxAndThreadsActions.kt`, since it already plans
  over all pinned threads of the machine.
- Pinned stands above the bots fold too, so it is the first block of the list (the brief asks for the very top).
- The Threads divider shows when Pinned or Priority has rows and drafts or other threads follow.
- Thread groups (`threadGroupsIndex`) stand after Pinned, the bots fold and Priority.
- The Arrange threads sheet now lists settled pinned threads, because the list shows them in Pinned.
- Pinned threads no longer take part in Priority holds, Mark all read or Clear read, as on web.
- Review round 1 (Codex `gpt-6.1-terra`, high) found two P1s and two P2s, all handled in `2ee145c44c`:
  - Running pinned bot coding work stays in Pinned while bot threads are listed (`showGoatBotThreads`). With bot threads
    hidden (the default) it stays in the bots fold, because idle bot work is hidden from the list then and would
    otherwise appear and vanish.
  - Move up and Move down of a pinned row plan from the shown Pinned order across machines with `PinOrderKeys.plan`
    (the Arrange sheet planner), keep the keys of hidden and snoozed pins reserved, and write keys with
    `writePinOrderKey`. A move that would rewrite a pin this phone may only read is refused before anything is sent.
    Unpinned rows keep `moveThread`.
  - Page one keeps old pinned threads (`retainPageOneNeedsYouAndRunning`), and `ThreadsScreen` finds the bots fold
    header by type for its scroll scope.
- Review round 2 (same reviewer, high): PASS, no P0/P1. One P2 left to fix forward: a move that rewrites several keys
  writes them one after another, so a failed later write leaves a partly changed order (`ThreadsRowActionsController.kt`,
  pinned move branch). The Arrange sheet writes the same way today.
- Delivery: this host's GitHub credential cannot push (HTTP 403), so the coordinator takes the branch as a git bundle
  and pushes it from another machine (coordinator decision 2026-12-26).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-pinned-threads-top` | Android pinned-threads lane | partition, entry type, screen, groups index, Arrange sheet, tests | see the branch tip (2026-12-26) |

## Verification Proofs
- `./gradlew :app:testPreviewDebugUnitTest --tests 'si.goat.mobile.ui.features.threads.ThreadsListPinnedTopTest'` on
  `18f7947860` (tests only, baseline code): 10 tests, 10 failed on the ordering assertions.
- `./gradlew :app:testPreviewDebugUnitTest` with `si.goat.mobile.ui.features.threads.*`,
  `si.goat.mobile.features.threads.*`, `Beta23ThreadsTopCollapseParityTest`, `Beta24ThreadListInboxTest` and
  `Beta12FastSyncAndParityTest` on the fix: 29 classes, 202 tests, 0 failures, 2 skipped.
- The same selection plus `Beta21ThreadListAndDecisionsTest`, `Beta21InboxDecisionsSearchUndoTest` and
  `Beta16ThreadsListPerfTest` on `2ee145c44c`: 32 classes, 263 tests, 1 failure, 2 skipped. The failure is
  `ThreadsKeyboardSelectionTest` line 74 (search open 100 ms after the shortcut, before any list logic). It passed in
  the 202-test run and in 3 of 3 runs alone on `2ee145c44c`.
- A wider run (`ui.features.threads.*`, `features.threads.*`, `Beta*` and two more classes, 3073 tests) on a loaded
  4-core host had 121 failures in 12 bots, voice, detail and pull-request classes plus four threads classes. The
  threads ones were the old order in three tests (updated) and a keyboard test timing out under load. The 12 other
  classes then passed when run alone: 235 tests, 0 failures.
- `node scripts/check-native-mobile-ratchets.ts`: exit 0, all native ratchets pass.
- NOT RUN: `pnpm check:ratchets` (this checkout has no `node_modules`, and the host was overloaded).
- NOT RUN: `testDevDebugUnitTest` and `testProductionDebugUnitTest` (`ci:mobile` on the PR runs them).
- NOT RUN: emulator Light and Dark captures (the coordinator collects them before the PR opens).

## Open Gaps
- Emulator Light and Dark captures of the Threads list with Pinned above Priority, for the PR evidence check.
- iOS (`apps/mobile-ios/Sources/Features/Threads/List/ThreadListPartition.swift`) is out of this lane's scope. Check
  it for the same order.
