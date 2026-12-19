# Native iOS Threads: Woke label, queued-message icon and Clear read threads

Lane S3, branch `goat2_nt_ios_s3g_threads_woke`, cut from the trunk at d10fb7821d (#6697 landed).

## Rows

| Row | Red | Fix | RN source |
|---|---|---|---|
| Woke label with its dismiss, and the queued-message icon | cd9b3aaf42 | f4bc1635b0 | thread-list-v2-items.tsx:486,562-569,588-595,1095-1135,1347; queued-message-icon.tsx |
| Clear read threads marks unread Priority rows read | 7c723ab696 | d789ccf925 | threadListPriority.ts:256-291, thread-list-v2-priority-header.tsx:41-47, threadListV2PriorityRead.ts |
| The preview read call clears unread | 7a884b32a7 | 573a57442a | threadEnvironment.visit |

Refactors 3cd5984bd6 and c68b148adb only move the trailing content and the Clear read plan into values.

- A ready card that woke shows a bell and bold "Woke" in the warning tone where RN does (`showsWoke ? Woke : status : time`).
  The tap marks the wake read through `markThreadRead` and is offered only where that call exists and the connection
  may operate the thread; VoiceOver gets RN's "Dismiss Woke notification" row action. A slim row keeps its time.
- A queued send shows RN's `tray.and.arrow.up` icon before the pin on card and slim rows.
- Clear read threads is enabled, as RN's `canClearRead`, when a held row has no rank of its own or a Priority row has
  an unseen completion or a wake (rank 2) that this connection can mark read. Clearing releases them and marks the
  rank-2 rows read. The demo's failed unread "Nightly Simulator Build Regression" row makes it enabled there.
- RN's visit passes `visitedAt` (the wake time for a Woke dismiss); `markThreadRead(threadID:)` has no timestamp, so
  the live call needs it.

Missing from the live client (for the live-client lane): the list lifecycle call that carries `isWoke` (RN `wokeAt`)
and `hasQueuedSend` (RN `queuedThreadKeys`), `markThreadRead` with `visitedAt`, Mark all as read, `providerID` and
the bot record fields on the thread summary. Until the lifecycle call exists the live list shows neither Woke nor the
queued icon, and Clear read threads releases held rows only.

## Verification

- Merged with trunk dd269d50d8. `swift test -j 4` (package, macOS host): 2066 XCTest tests, 48 skipped, 0 failures; 354
  Swift Testing tests passed. `swift build -Xswiftc -warnings-as-errors`: Build complete. check-discipline: 0 findings.
- Evidence: headless `ThreadsTabSnapshotTests` on GOAT Dev iPhone, new state `woke-queued`.
- NOT RUN: VoiceOver on a device; interactive simulator capture through Phone Use (`device_access_disabled`).
