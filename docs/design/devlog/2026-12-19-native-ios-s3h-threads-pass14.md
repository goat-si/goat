# Native iOS Threads: pass 14 read actions (Mark all as read, read failed rows, visit times)

Lane S3, branch `goat2_nt_ios_s3h_threads_pass14`, cut from the trunk at 217bd23bea (#6718 landed).

## Rows

| Row | Red | Fix | RN source |
|---|---|---|---|
| P14B-09 a read failed row reads as ready, with its time | e8c6b20715 | a588a97610 | threadListPriority.ts:86-94, thread-list-v2-items.tsx:480,484 |
| P14B-07 Mark all as read takes every unread Priority row | 2a9229ef52 | 0564f377a0 | threadListPriority.ts:228-248, thread-list-v2-priority-header.tsx:43,49-81 |
| P14B-10 visit times, restore on failure, Clear read scoped to this layout | 355cd9084b | 3e510d9fab | thread-list-v2-items.tsx:562-582, threadListPriority.ts:256-310 |

Refactors 8ab7b5438c and 3a2f07c483 only add the Mark all plan with one executor for both Priority actions, the
`visitedAt` parameter, `wokeAt` on the row lifecycle and the `dismissWoke` row action.

- P14B-09: RN shows a failed run the person has seen as ready (`hasUnseenRunFailure`). Native has no run times, so a
  failed thread with nothing unread reads as ready, on screen and to VoiceOver. A usage limit stays Limited. Two older
  tests that built a failed row with nothing unread now build an unseen failure, which keeps what they test.
- P14B-07: RN's Mark all as read uses the single-row visit for each target (no bulk call). It takes every Priority row,
  whatever its rank, with an unseen completion or a wake on an operable environment, when the read call exists.
- P14B-10: a Woke dismiss visits at `wokeAt`; remote Read visits at a wake still ahead of now, else now; both
  Priority actions visit at the latest wake still ahead of now, else now. A failed visit restores the row's hold. Clear
  read only looks at the rows this layout's Priority header shows. The new test first used the real clock while the
  view model runs on the fixture clock; the fix commit corrects that test.

Missing from the live client: `markThreadRead(threadID:visitedAt:)` and the row lifecycle's `wokeAt` (RN
`threadWokeAt`), plus the earlier list (`isWoke`, `hasQueuedSend`, `providerID`, bot record fields).

P14B-08 (shared with S1): the call for the thread screen's visit tracking is
`ThreadListClientResolver.resolve(workspace.client)?.markThreadRead(threadID:visitedAt:)`, with `visitedAt` the later
of the thread's `updatedAt` and its lifecycle `wokeAt` (RN `threadVisits.ts:139-146`), each time the shown thread
advances. Then `await workspace.refresh()`: a changed snapshot bumps the list's `hostRevision`, which reloads the page
and the row data, and popping the thread screen bumps `rowDataToken` as well.

## Verification

- Merged with trunk f355c1609a. `swift test -j 4` (package, macOS host): 2161 XCTest tests, 55 skipped, 0 failures; 366
  Swift Testing tests passed. `swift build -Xswiftc -warnings-as-errors`: Build complete. check-discipline: 0 findings.
- Evidence: headless `ThreadsTabSnapshotTests` on GOAT Dev iPhone, new state `priority-cleared`.
- NOT RUN: VoiceOver on a device; interactive simulator capture through Phone Use (`device_access_disabled`); a live host.
