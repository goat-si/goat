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
