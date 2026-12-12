# P12-4: incremental parent-to-child and launcher-owner indexes

Lane: PRD Part 12 Wave B, PABCD lane 2/3. Base: `origin/goat2` @ `fb8783cac0773671b07170190d73156f72151cd7`.
Branch: `perf/p12-4-incremental-child-index`. Class: C3 (shared client-runtime registry read by web, desktop and mobile).

## Problem (base)

- `packages/client-runtime/src/goat2/threadRegistry.ts` `getGoat2ChildCards` calls `selectGoat2ChildCards` over the
  whole card map on every call: it builds a fresh launcher-owner index (one pass over all cards) and scans every card
  (second pass). `threadMethod.ts` `emitSnapshot` calls it on every parent snapshot (own-thread events included), and
  each call returns a new array even when nothing changed.
- `recordGoat2ThreadCards` / `removeGoat2ThreadCard` call `launcherChange(reg.cards.values(), [card])` for every
  arriving or leaving card while any child list is open: one pass over all cards per card (quadratic on a card replay).
- Missed notification: `childCardViewEqual` ignores `launchedBy.environmentId`, `via` and `kind`, so an update
  that only moves a delegated child to another launcher machine changes `getGoat2ChildCards` for two parents and tells
  neither (their open thread keeps the stale child list until something else re-projects it).

## Design

Kept per wire in `WireRegistry`, updated on upsert, removal, clear and environment-id change:

| index | maps | role |
|---|---|---|
| `cardsByKey` | registry key -> card (existing `cards`) | storage, unchanged key format |
| `cardOrder` | registry key -> insertion ordinal | child lists keep the base order (card-map insertion order) |
| `parentsByChild` | registry key -> canonical parent key | where the card is listed now (at most one parent) |
| `childrenByParent` | canonical parent key -> (registry key -> card) | members of each child list |
| `childSelections` | canonical parent key -> frozen array | cached `getGoat2ChildCards` result, dropped on any member change |
| `launcherOwners` | shared `LauncherOwnerIndex` (`@goat2/client` cardSync) | same `ownerOf` as base; built lazily, then add/remove |
| `nodeCardCounts` | remote node id -> held cards | detects a machine's first/last card (owner flips on `cardsByNode.has(env)`) |
| `delegatedChildrenByLauncher` | launcher thread id -> registry keys | delegated cards whose owner depends on who holds that id |
| `delegatedChildrenByEnv` | launcher environment id -> registry keys | delegated cards whose owner depends on that machine being held |

Placement of one card (same rules as base `parentKeysForCard` / `selectGoat2ChildCards`):
- `parent.threadId` set: parent key = local id, or `encodeRemoteMachineThreadId(card.machine.nodeId, parent.threadId)`.
- delegated (`parent === null`, `launchedBy.via === "delegate_task"`, kind launch/absent): owner = `null` without an
  environment id, else `launcherOwners.ownerOf`; undefined owner = listed nowhere; the launcher's own card is never its
  own child.
- Canonical keys: a lookup decodes and re-encodes a remote id (`goat2-remote:uuid%2Dx:t` and `goat2-remote:uuid-x:t`
  read the same list); a placement whose key a lookup can never produce is listed nowhere (base never returned it either).

Transitions (one batch collects parent keys, then notifies each listener once, as today):
- upsert, new key: ordinal, `launcherOwners.add`, node count +1; re-place the card; then re-place only the delegated
  cards indexed under `card.id` and, when this is the node's first card, under that node id.
- upsert, existing key (id and node fixed by the key, so owners do not change): swap delegated index entries, re-place
  the card. Moved: both old and new parent notified. Same parent: member object replaced and selection dropped;
  notified only when `childCardViewEqual` says the view changed (running-child excerpt-only stays silent, but the next
  read returns the newest card object, like base).
- removal: drop member (parent notified), indexes, ordinal, `launcherOwners.remove`, node count -1; re-place
  delegated cards under its id and, on the node's last card, under that node id.
- clear: notify every parent with members and every own-card key; reset all indexes.
- environment id change: new `launcherOwners`; re-place every delegated card with an environment id; notify moves.
- Any re-placement that moves a card drops both selections and notifies both parents (fixes the missed notification).

Cost: a child tick touches only that child and its parent; a read of an unchanged list returns the cached array; an
arrival touches only cards whose launcher names its id or its machine. Memory: empty sets/maps and selections are
deleted; an empty list returns one shared frozen empty array.

`threadMethod.ts`: no change planned. It already emits one snapshot per child-list notification and reads the list
fresh; with the index, every notification means the list changed, and the read becomes O(1) on a clean list.
`selectGoat2ChildCards` (pure, any card map, used by bot channels) keeps its current behaviour.

## Tests (RED on base first)

- `threadRegistryChildIndex.test.ts`: proxy-counted cards; 47 children of one coordinator tick 10 times in one
  `cards_changed`-sized batch each with 600 unrelated cards (local parents, a remote lane with delegated children)
  -> 0 reads of unrelated cards, 1 notification per batch, 0 for an unrelated subscribed parent, identical array across
  repeated reads; unrelated arrival/removal -> 0 unrelated reads and the coordinator's array reused.
- launcher environment change on a view-equal update notifies old and new parent (base: neither).
- reparenting, deletion, clear and canonical remote ids; index sizes return to zero after removal/clear.
- seeded random operation sequence (upsert, reparent, delegate across 3 machines, remove, env change, clear) checked
  after every step against `selectGoat2ChildCards` over the same map for every candidate parent key, order included,
  and every list that changed was notified.
- `childCardCoalescing.test.ts`: existing excerpt-only suppression kept; plus remote-machine children of a remote
  parent batch the same way.
- mobile `long-thread-perf.test.tsx`: 47 children, deterministic simultaneous ticks after the live burst (excerpt-only
  rounds -> 0 snapshots; status rounds -> 1 snapshot per round), bottom-of-thread baseline (last visible item, turn
  targets map and feed tail unchanged by child ticks). Counts only, no wall-clock assertions.

## Gates

`pnpm --filter @goat2/client-runtime typecheck` and affected tests; `pnpm --filter @goat/mobile typecheck` and the
two mobile perf tests; `pnpm check:ratchets`; `node scripts/check-discipline.ts origin/goat2 HEAD`.


## Decisions during build (2026-12-12)

- A-gate (Grok 4.7, PASS-WITH-FIXES): P1 self-exclusion narrowed to base's predicate (only the owner machine's card
  with the launcher's id); P1 order kept by sorting members on the arrival ordinal, locked by a reparent test. P2s
  adopted: every delegated card with a launcher environment id is indexed whether listed or not; node counts cover
  only cards with a machine; the owner index is told about an arrival right after the map write, before any owner
  question; an environment-id change replaces the owner index and places every delegated card again.
- Aside advisor (Opus 5.5, via `aside exec -m opencodex/anthropic/claude-opus-5-5`): no gap in the affected set;
  its batch and reentrancy notes became tests (listener recording a card while being told; seeded batches with
  repeated keys).
- The seeded differential test found lists told twice with no net change inside one batch (a card joining and leaving,
  or a launcher arrival pulling a child in that the child's own update in the same batch pulls out again; base tells
  these too). Each call now remembers the members of a list it first touches and tells only lists whose card
  objects differ at the end (cost: the touched lists' members only).
- Child-list listeners are keyed by the canonical parent key, so a reader under another encoding of a remote id is
  told (base never told it).
- `threadMethod.ts` unchanged: one snapshot per notification already, and its child-list read is now a cached array.

## Evidence

RED on base (`fb8783cac077`), new tests in `threadRegistryChildIndex.test.ts`:
- repeated `getGoat2ChildCards` reads of an unchanged list return new arrays;
- a delegated child moved by a `launchedBy.environmentId`-only update tells neither launcher;
- a reader under `goat2-remote:uuid%2Dlidge:thr_lane` is never told;
- 10 ticks of 47 children plus one unrelated arrival and removal read unrelated cards 16,338 times (after: 0);
- mobile `long-thread-perf.test.tsx`: `coordinatorChildListReused` false on base; snapshot counts equal.

After (`627d2cee4b5f`):
- `pnpm --filter @goat2/client-runtime typecheck`: exit 0.
- `packages/client-runtime` `vp test run`: 437 files, 4,897 tests passed.
- seeded differential, one-off 300 seeds x 400 steps: passed (the committed test runs 4 seeds).
- `pnpm --filter @goat/mobile typecheck`: exit 0.
- mobile `long-thread-perf.test.tsx` + `ThreadBottomAsyncPerf.test.tsx`: 5 tests passed; with
  `GOAT2_LONG_THREAD_PERF=1` (3 runs) passed. 47 lanes: status rounds 1 snapshot each, 5 excerpt-only rounds 0, another
  coordinator's 47 lanes 0, same child-list array, turn-target map changes 0, bottom item and visible count unchanged.
- `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

Out of scope: `shellMethod.ts` still runs a full `launcherChange` per arriving card for its own sidebar dirty keys
(outside this lane's paths).

