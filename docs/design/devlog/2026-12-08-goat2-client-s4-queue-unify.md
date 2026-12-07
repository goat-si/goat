# goat2-client slice 4: Web and Mobile queue semantics unified on fold.rs

## Goal

Owner decision (2026-12-07, building on slice 2, `docs/design/devlog/2026-12-07-goat2-client-s2.md`): Web and Mobile
show one queue, computed by one TypeScript port of the queue arms of `crates/goat2-thread-store/src/fold.rs` in
`@goat2/client`. The divergences slice 2 recorded resolve to fold.rs, and Web's hand-ported queue state machine in
`apps/web/src/host/deriveThread.ts` is deleted.

## Baseline

`origin/goat2` at `350c90e2f` (2026-12-07). Slice 2 measured the base Web `deriveThread` and the base phone
`deriveGoat2PendingQueueIds` disagreeing on 1,981 of 5,000 seeded traces. On this baseline the base
`applyQueueFoldLine` disagrees with fold.rs (scratch oracle below) on 4,995 of 5,000 traces with counters and request
times ignored.

## Plan (P), as revised after A

1. `queueFold.ts`: `applyQueueFoldLine` is a line-for-line port of fold.rs `apply` + `apply_event` for the queue
   fields: queued, starting (with the post-event retain), pending and steered steers, holds, open requests (incl.
   `ensure_resend`'s own resend request), the active run, `lastRunOutcome`, counters. A checkpoint line still restores
   its fold (client replay; the store never restores from its own checkpoints). New: `pendingQueuedInputs` (= the
   host's `pending_in`), `queueRows` (queue rows vs admitted starts) and `createQueueReplay` (caught-up fold seeded at
   its seq, then every later line).
2. `queueTracker.ts`: the tracker holds that Fold. Each line's move of an input between places in the fold (queued,
   carried by the active run, steering, steered, held, gone) is written into the platform draft, event-aware for "gone"
   (delivered as a turn keeps its run and read time; refused, cancelled and dropped cancel it; a finished run, an expired
   or read steer keep history). Drafts therefore never disagree with the fold.
3. Phone `threadProjectionQueue.ts`: same exports; the projection's call signature is kept (the run and request arguments
   are unused: the fold tracks both). `deriveGoat2PendingQueueIds` returns the host's pending queue in host order,
   admitted starts and child wakes included (the reorder payload the host validates against).
4. Web `deriveThread.ts`: queue, starts, steers, holds, fallbacks and its own `ensureResend` replaced by
   `createQueueReplay`; rows from `queueRows`; the active run and its start time from the fold (also after a checkpoint);
   the fold's own resend requests shown like opened ones; transcript delivered/shown logic kept, unmarked when the fold
   puts an input back in the queue.
5. Proof: a committed fold.rs oracle and committed cross-client checks (Verification).

## Audit (A)

Terra (gpt-6.1-terra xhigh) P/A at `350c90e2f`: CHANGES. Dispositions:

1. P1 placement-only draft reconcile loses transcript meaning: accepted. Moves to "gone" are read per event (P2 above);
   a new run.started also rewrites inputs it carries again. Tests: draft moves in `queue.test.ts`, a 5,000-trace
   invariant (waiting drafts clean, held drafts held, carried drafts on the active run, rows equal `queueRows`), and the
   full phone projection suites.
2. P1 Web replay boundary: accepted after checking the store. The live window is only ever cut at a checkpoint line
   (`liveLineWindow.ts` `trimLiveLines`) and `checkpointFold` is set only from live checkpoint lines, so a fold without its
   line in the window always predates the first held line; seeding at `firstSeq - 1` is exact without a stored seq, and
   any checkpoint line in the window wins (`resolveCaughtUpFoldSeq`). The cursor is not used on Web.
3. P1 reorder payload must be the host's pending queue: accepted (P3 above).
4. P2 oracle reproducibility: accepted. Committed `packages/goat2-client/oracle/` (Rust harness over the real
   `goat2_thread_store::fold::apply`, run script, node CLI); the digests file names the fold.rs commit; the test names
   the first failing seeds. The checkpoint wrapper is tested on its own. Cross-client checks use the real Web
   `deriveThread` and the real phone projection.
5. P2 subtleties (resumed message request kept in place with its first time, counters, start time validation, reach
   evidence, unknown run with nothing to hold): accepted, each tested in `queue.test.ts`.
6. P2 Web restore and requests: accepted (P4 above). P6 starting policy: Terra called it defensible.

## Divergences resolved (owner-approved alignment)

| Line | Before | Now (both clients, = fold.rs) |
|---|---|---|
| `run.finished completed`, run never reached the engine | phone dropped the run's inputs | kept queued; held behind `resend:<run>` when that request is open |
| `input.delivered refused` / `unknown` as a turn | phone cleared a pending steer anyway | only a steer outcome settles a pending steer; an unknown steer also takes an accepted (steered) one into the hold |
| `input.changed cancelled` | phone also removed it from the active run (and steers) | only leaves the queue |
| `input.steering` / delivery for an input in no list | phone added the bare id, Web used its accepted-text fallback | nothing moves |
| caught-up fold | Web replaced queue/starting after replay; phone seeded at the fold seq | both seed at the fold seq and fold the later lines |
| admitted start (`startingInputIds`) behind a running run | phone: queue row until its run.started; Web: the next run's start | the next run's start on both (never a queue row); still in the host pending queue for reorder |
| repeated id, `resend` / declined puts | Web and phone deduplicated | as fold.rs (the host never writes repeats) |

Updated tests that pinned the old behaviour: `packages/goat2-client/src/queue.test.ts` (both frozen base digests
and the "completed before engine drops" pins replaced), `packages/v1/client-runtime/src/goat2/threadProjection.test.ts` (an
admitted start behind a run, and the Stop-held check, now on the unified start rule), `apps/web/src/host/store.streamingPerf.test.ts`
(repeated checkpoint id).

## Decisions

- Admitted starts are never queue rows on either client: a pure function of the fold, and the rule the Web already
  shipped. The phone's old rule needed history (admitted while a run was active) that the fold does not hold.
- The phone's display filters stay in the phone: child-completion wakes draw as notifications, an input with its own
  `user_message` item is drawn by it, and a steer-mode row taken into a running run draws as a steer on both
  surfaces (Web `steering` "accepted", phone `steerHandoff`).
- `QueueTracker` keeps a `startingInputIds` view because the phone projection reads it for `queueHeld`.
- One queue-only wiring change in `packages/v1/client-runtime/src/goat2/threadProjection.ts` (outside the lane's listed
  files, needed for Terra C1 P1 below): after each line the projection adds the fold's own open resend requests to its
  request list, and a later `request.opened` for one keeps the fold's first time. Nothing else in that file changed.

## Code review (C)

Terra (gpt-6.1-terra xhigh) C round 1 at `72cd42cc2`: CHANGES. Dispositions (fixed in the next commit):

1. P1 the phone held a steer (or an unknown run's inputs) behind a resend request that fold.rs opens without a
   `request.opened` line, and showed no resend/drop prompt (the Web showed one). Pre-existing on the phone; fixed by the
   wiring above (`foldResendRequests`). Tests in `threadProjectionQueue.unify.test.ts`: prompt shown, resend returns the
   message to the queue, drop removes it, host wording keeps the first time; both fail without the fix.
2. P1 the oracle built into a `target/` under the scratch folder: fixed. `oracle/run.sh` keeps only the manifest and
   source in scratch and builds into this worktree's own `target/`; the earlier scratch build folder was deleted.
3. P2 RFC 3339 check used `Date.parse`: replaced by a port of `serde_util::is_rfc3339` (leap second accepted, Feb 30,
   lower-case `t`/`z`, hour 24 rejected); the resend summary is clamped like `clamp_chars` (200 scalar values). 17
   fixed oracle traces cover these against fold.rs (`fixedDigests`).
4. P2 Web: a host `request.opened` after the fold's own resend request kept the generic ask text and replaced the time:
   now the host wording replaces the text and the first time stays (test in `deriveThread.queueUnify.test.ts`).

Terra C round 2 (final) at `fab44172a`: CHANGES. Fixed forward (no further review round, per the two-round rule):

1. P1 the phone skipped a fold resend request whose id it already held as answered, so a run's `resend:<runId>`
   reopened after an earlier one (an unknown steer answered mid-run, then a steer still sending at the run's end) hid
   the held steer with no prompt. The projection now replaces a settled entry when the fold holds the id open again.
2. P2 Web kept one ask per request id forever: a reopened id now adds a new ask (`ask-<id>-2`, ...).

Both have a regression test of that exact sequence (resend and drop outcomes on the phone); each fails without its fix.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r3_l6_queue_unify` | R3-L6 | this slice | base `350c90e2f` (2026-12-07) |

## Verification Proofs

VERIFICATION_PLACEHOLDER
