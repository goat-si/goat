# Web: Mark all read in one state update

Branch base: `origin/goat2` `0c1534da02`. Scope: `apps/web`, `packages/goat2-client`. No Rust and no protocol change.

## Goal

"Mark all read" on a Priority list with thousands of unread threads updates the page once. Today the tab freezes.

## Baseline

Inferred from code at `0c1534da02`:

- `apps/web/src/sidebar/ThreadSidebarList.tsx:704-728` `runRead` is the one runner for Mark all read (Priority header's
  organize popover, plain and virtual list) and Clear read. It calls `markPriorityRead`
  (`packages/goat2-client/runtime/state/threadListPriority.ts:271-286`), which visits one thread after another.
- Every visit is `markRead` in `apps/web/src/threads/ThreadMode.tsx:192-222`: it copies the whole `readPositions` map,
  `UiStore.set` (`apps/web/src/ui-state/uiState.ts`) serializes the whole UI state to `localStorage`, and the new
  `readPositions` object makes `createListCardsProjector` (`apps/web/src/threads/listCards.ts`) run its full pass.
  A local thread writes a second time when the host answers, even when nothing changed.
- A remote thread's visit returns without waiting for the network, so those visits run as one chain of microtasks.
- There is no command palette entry, shortcut or per-group action that marks several threads read. The other callers
  of `markRead` are opening and leaving one thread. `apps/web/src/app/BotChat.tsx` marks its one open thread itself.

## Decisions

As built, after the plan audit:

1. `apps/web/src/threads/markThreadsRead.ts`: `markThreadsRead(port, keys)` returns the keys that could not be marked.
   - It takes every position (`appliedSeq`, answer key) from one card snapshot at the press and shows them all with one
     `setUi`. Manual unread marks live under a storage key of their own and are cleared with one write, only when a
     thread has one.
   - Each local thread gets a `ReadVisits` generation, as before. Remote threads are left to `useRemoteReadSync`, which
     restarts once instead of once per thread and keeps its limit of 4 sends at a time.
   - All local `mark_read` commands go out at the press, each with its position from the press. The plan had at most 8 on
     their way. The audit showed what that loses: positions are stored at once, so closing the page during a long batch
     left the unsent threads read on this device only, and nothing sends them again. The host answers each command in
     its own task and keeps the highest position (`crates/goat2-host-ports/src/bot/attention.rs:388`). It takes them one
     after another, so the time limit grows with the batch: 15 s, plus 20 ms for each further read.
   - When all answers are in, every read settles and one `setUi` applies what differs: rolled back positions,
     `hostReadState`, spent first-seen answers. With nothing to change there is no write.
   - A thread the person marked unread meanwhile is left alone. A refused thread gets its manual unread mark back unless
     a newer read of it has begun.
2. `UiStore.set` ignores an empty patch (no write, no notification).
3. Opening and leaving a thread use the same function with one key. A read that the host takes no longer writes twice.
4. `markPriorityRead` takes `markRead(threads) => failed threads` and restores all failed rows in one call. The list prop
   `onMarkRead(id)` became `onMarkThreadsRead(ids)`. Clear read uses the same path.
5. `withFoldedUnseen` looks released rows up in a set.
6. `apps/web/src/sidebar/runPriorityRead.ts` holds what `runRead` did. After the reads settle, a released row that ranks
   again may be held again, without another partition pass.

Writes to expect: one at the press. A second one only for a refusal, or on a client that did not know yet that its host
keeps read state.

A separate lane adds `mark_read_many` to the host. It replaces only the sending step in `markThreadsRead`.

## Audit

Plan audit (Claude Opus 5.6, high): 0 P0, 1 P1 (unsent reads lost when the page closes). Folded in with the P2 (a second
partition pass after success) and the P3s before the code.

Code review (Claude Opus 5.6, high) of `32115c877d`: 0 P0, 0 P1. Fixed from it: the P2 (one 15 s limit for the whole batch),
the second partition pass for a row that still ranks, a test name that claimed too much, and tests for an unanswered
read, for cards the host sends while it answers, and for holding a row that came back.

## Verification Proofs

Counted in `apps/web/src/threads/markAllRead.test.tsx`: the real app, the real button, a stub host.

| Threads | Code | UI state writes | Full list passes |
|---|---|---|---|
| 200 local | `0c1534da02` | 400 | 400 |
| 200 remote | `0c1534da02` | 200 | 200 |
| 2,000 local | this change | 1 | 1 |
| 2,000 remote | this change | 1 | 1 |

At `0c1534da02` the 2,000 thread run was stopped after about eight minutes without a result, so the counts there come from
200 threads.

While the host sends every card again as read, the list draws a few more times: at most once per 100 ms, as for any
card traffic. The state is not written again.

`host-core-src-lines` in `pnpm check:ratchets` is red at `0c1534da02` (88049 of 88000) and unchanged here. This change touches no
Rust.

NOT RUN: a browser run against a live host with thousands of unread threads.

## Open Gaps

- Refused reads come back once all answers of the batch are in. A page closed before that keeps the refused threads read
  on this device. `mark_read_many` gives one answer for the whole batch and closes most of that gap.
