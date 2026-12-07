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
   fold seq): accepted, nothing unified there; the phone's seeding moved unchanged. The committed digest seeds a
   mid-log fold before the first line (it does not run `resolveCaughtUpFoldSeq` or the phone's projection); the
   seq-boundary path (`deriveGoat2PendingQueueIds`: `resolveCaughtUpFoldSeq`, then seeding when the first later line
   arrives) is covered by the scratch base-vs-new run below.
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

Terra C round 1 at `c8c725559c`: APPROVE, no P0/P1. Terra reproduced both digests from the base source with the same
harness. Fixed forward:

1. P2 the digest does not cover the caught-up seq seeding or an independent full replay: A2 above now says what it
   covers. The trace generator builds checkpoints and picks later events with the moved Fold reducer, which is the base
   reducer verbatim (fold digest 3ef264de equal on base and new), so it cannot hide a reducer change.
2. P3 blank line at end of two new files: removed.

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
| `goat2_r3_l2_goat2_client_s2` | R3-L2 | this slice | base `6a58c05b5aa`; `c8c725559c` (Terra C APPROVE), then the C-fix commit (2026-12-07) |

## Verification Proofs

Observed on this branch over base `6a58c05b5aa` (2026-12-07, one lane Mac, not the owner's daily machine).

- Scratch differential checks (not committed; base files copied from `6a58c05b5aa` next to the new ones):
  - Phone queue, 20,000 seeded traces of 50 lines (35% start mid-log, half of them with no checkpoint line):
    `deriveGoat2PendingQueueIds` (incl. `resolveCaughtUpFoldSeq` and the caught-up seeding), the tracker's sets and
    order, every draft and the pending ids after every line, the evicted-line Fold after every line, and
    `resolveCaughtUpFoldSeq`: 812,368 checks, 0 mismatches.
  - Phone child helpers and row builders (`parseChildCompletionWakeHeader`, `firstLine`, statuses,
    `buildChildSubagentTurnItem` local and remote, `buildChildWakeNotificationItem`) over random strings and cards:
    300,000 checks, 0 mismatches.
  - Web child rows (helpers, `buildChildStartedSubagentItem`, `applyChildStarted/ReportedSubagentItem`, coalesced wake
    sequences): 366,354 checks, 0 mismatches.
  - Web `localStorageOutbox` with a fake global `localStorage` in 15 scenarios (missing, array, null, object, number,
    bad JSON, empty string, throwing getItem / getter / setItem, missing global, cyclic, BigInt, normal save): result,
    thrown or not, call order and stored data equal: 0 mismatches.
  - Frozen digests from the base phone code over 2,000 seeds: tracker `710fa3b4`, fold `3ef264de` (also reproduced
    independently by Terra); the committed `queue.test.ts` reaches the same values through the shared modules.
- `pnpm -r --workspace-concurrency 4 typecheck`: exit 0 (web incl. `tsconfig.v1.json`, mobile, client-runtime).
- `pnpm check:ratchets`: exit 0.
- `pnpm --filter @goat2/client test`: 5 files, 33 tests passed; `tsc -p tsconfig.json` clean.
- `apps/web` `vitest run --project unit`: 772 files, 5,271 passed, 1 skipped (incl. the new outbox StoragePort test).
- `packages/v1/client-runtime` `pnpm test`: 449 files, 5,079 passed.
- `pnpm --filter @goat/mobile test --maxWorkers=6`: 800 files, 7,788 passed, 1 skipped.
- `expo export --platform ios` (scratch output): iOS bundled 6,141 modules; the Hermes bundle carries the shared
  delegated-task text.
- `node scripts/check-discipline.ts HEAD^1 HEAD`: 0 findings; `git diff --check` clean after the C fix.

NOT RUN: Android Metro export; real phone or simulator session; live host / Dev app; Playwright and browser suites;
Rust suites (no Rust changed). The full suites ran on `c8c725559c`; the C-fix commit changes only end-of-file
blank lines and this devlog.

## Open Gaps

1. Web queue fold stays in `deriveThread`; the divergence rows above need owner decisions before it can share the
   tracker.
2. The phone has no `StoragePort` user yet (it persists through its own stores).
3. `docs/structure/00_map.md` / `40_deps.md` still lack a `packages/goat2-client` row (owner-edited; proposed in the
   pilot report).
