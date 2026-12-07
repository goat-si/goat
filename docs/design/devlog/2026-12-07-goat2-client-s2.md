# goat2-client slice 2: shared child-subagent helpers, queue fold/tracker, first StoragePort consumer

## Goal

Second `@goat2/client` slice after the pilot (#4274, `6a58c05b5aa`). Move duplicated pure GOAT 2 host-protocol
logic that Web (`apps/web/src/host/`, `apps/web/src/v1/seam/goat2/timeline/`) and Mobile
(`packages/v1/client-runtime/src/goat2/`) each carry into `packages/goat2-client`, make the clients consume it with
no behaviour change (seeded random-trace differential checks at 0 mismatches against the base code), and give
`StoragePort` its first real consumer.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `6a58c05b5aa` (2026-12-07). Observed by reading the code there and by a scratch run:

- Child subagent helpers are duplicated: `apps/web/src/v1/seam/goat2/timeline/childSubagentRows.ts` and
  `packages/v1/client-runtime/src/goat2/threadProjectionSubagents.ts` both define the child wake header regex and
  `parseChildCompletionWakeHeader`, `firstLine`, the provider slug rule (web `validProviderSlug`, phone `slug`: the
  same pattern and 64-character limit), `mapChildSubagentStatus`, `mapChildNotificationOutcome`, the delegated-task
  summary text and the subagent title rule (card title, else first line of the task, else `Subagent`). Web emits
  encoded rows, the phone decodes through Effect Schema: the row builders stay per client.
- The client queue fold exists three times, each a hand port of the queue arms of
  `crates/goat2-thread-store/src/fold.rs`: web `apps/web/src/host/deriveThread.ts` (`deriveThread`, queue entries
  interleaved with transcript rendering), the phone's id-level `Goat2QueueTracker` in `threadProjectionQueue.ts`
  (mutates input drafts with Effect `DateTime` times), and the phone's Fold-level `applyEvictedQueueFoldLine` (keeps a
  retained Fold current when the in-memory line cap evicts lines).
- Scratch check (not committed): 5,000 seeded random traces through the base web `deriveThread` (`queued` ids) and
  the base phone `deriveGoat2PendingQueueIds`: they disagree on 1,981. See "Queue divergences".
- `StoragePort` had no consumer. Web persisted the outbox through `localStorageOutbox` (`apps/web/src/host/outbox.ts`):
  raw `localStorage`, every error swallowed.

## Plan (P), as revised after A

1. `src/childSubagents.ts`: the shared helpers plus `childSubagentTitle` and `delegatedTaskSummary`. Web
   `childSubagentRows.ts` and phone `threadProjectionSubagents.ts` import them and export them again under their current
   names; row builders, wake-title rules and coalescing stay per client.
2. Queue, phone only in this slice: `src/queueFold.ts` (the Fold-level reducer, moved as `applyQueueFoldLine`, with
   `emptyFold` and `resolveCaughtUpFoldSeq`) and `src/queueTracker.ts` (the id-level tracker, generic over the
   platform's draft and time type: `QueueInputDraft<At>`, `QueueInputFactory<At, D>`, `ParseQueueTime<At>`). The
   phone's `threadProjectionQueue.ts` keeps its drafts, factory, Effect time parsing and `deriveGoat2PendingQueueIds`
   and exports every former name (`applyEvictedQueueFoldLine`, `createGoat2QueueTracker`, ...). Web `deriveThread` stays
   local: see Decisions.
3. `src/storage.ts`: `loadStoredJson` / `saveStoredJson` over a lazily looked-up `StoragePort`. Web
   `localStorageOutbox(key, storage = browserLocalStorage)` uses them; the exact error contract is kept.
4. Tests in `@goat2/client` (unit + frozen-digest regression) and scratch differential checks against the base files.

## Audit (A)

Terra (gpt-6.1-terra xhigh) P/A round 1 at `6a58c05b5aa`: CHANGES. Dispositions:

1. P1 queue tracker, phone fold, web and fold.rs differ materially; a tracker-vs-fold zero-mismatch claim cannot hold
   without explicit policies: accepted. Confirmed by a scratch run (the tracker and the fold disagree on 1,563 of 2,523
   seeded traces, mostly ids that are in no queue). No tracker-vs-fold assertion is committed; the web queue stays local;
   the divergences are listed below and the main one is pinned by tests.
2. P1 caught-up fold replay differs (web replaces queue/starting after replay, phone seeds the whole tracker at the
   fold seq): accepted, nothing unified there; the phone's seeding moved unchanged and is covered by the digest (35% of
   the seeded traces start mid-log, half of them with no checkpoint line).
3. P2 StoragePort error contract: accepted. Lazy lookup per call; missing key, throwing lookup, throwing `getItem`,
   invalid JSON, valid `null`/object, cyclic and BigInt values, throwing `setItem` all covered (package tests and a
   scratch base-vs-new run comparing results, call order and stored data).
4. P2 Effect/`DateTime` and `@goat/contracts` leak: accepted. The package takes contracts-rs values and generic drafts;
   the phone adapter owns drafts and time parsing; former exports kept.
5. Differential oracle and committed regression: accepted. Frozen digests computed from the base phone code are
   committed (`queue.test.ts`); the scratch checks compare base and new observable output (below).
6. CI paths: Terra confirmed `v1-packages.yml`, `ci.yml` and `lane-merge.sh` already cover `packages/goat2-client`.

## Queue divergences (recorded, not converged)

From Terra's per-event matrix and the scratch run; "phone" is the tracker and Fold reducer now in `@goat2/client`.

| Line | Difference |
|---|---|
| `run.finished completed`, run never reached the engine | phone drops the run's inputs even with `resend:<run>` open; fold.rs:790-806 and web keep them queued, or hold them when resend is open. Pinned in `queue.test.ts`. Owner question. |
| caught-up fold | web replaces only queue/starting after replay (`deriveThread.ts` end); phone seeds the tracker at the fold seq. |
| admitted start (`startsRun`) behind an active run | phone shows it as a queue row until its `run.started` (`waitingStartIds`); web shows it in `starting`. Display policy pinned by both clients' tests. |
| `input.steering` / unknown delivery for an id in no queue | phone adds/holds the bare id; web uses its accepted-text fallback; fold.rs moves only what it finds. |
| `input.delivered refused` / `unknown` | phone clears the pending steer whatever `as` says; web and fold.rs only for a steer. |
| `input.changed cancelled` | phone also leaves the active run; web keeps it there. |

## Decisions

- Web `deriveThread` does not move onto the shared tracker in this slice (Terra P1 + scratch evidence): converging the
  rows above changes what one client shows, so it needs an owner decision per row first.
- The tracker is generic over the draft and time type instead of exposing hooks: the move is then the phone's code
  verbatim apart from types, which the frozen digest proves.
- `StoragePort` gets a JSON helper with the outbox's exact semantics, valid non-array JSON included (the outbox did not
  check the shape before either).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_l2_goat2_client_s2` | R3-L2 | this slice | base `6a58c05b5aa` (2026-12-07) |

## Verification Proofs

VERIFY_PLACEHOLDER

## Open Gaps

1. Web queue fold stays in `deriveThread`; the divergence rows above need owner decisions before it can share the
   tracker.
2. The phone has no `StoragePort` user yet (it persists through its own stores).
3. `docs/structure/00_map.md` / `40_deps.md` still lack a `packages/goat2-client` row (owner-edited; proposed in the
   pilot report).
