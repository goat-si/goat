# Steer lands at the bottom of the timeline (lane ST)

## Goal
A steer sent while a turn runs shows at the bottom of the thread the moment it is sent, below everything already on
screen (the text streaming at that moment included), and everything the agent produces after it (reasoning, tool rows,
text, the Thinking row) shows below it as it arrives, without a jump when the host logs the steer.

## Baseline & Audit Evidence
Baseline `origin/goat2` dea308cda0. Reported: owner screenshot, desktop thread 2026-12-07 20:33 KST (steer bubble up
among the reasoning rows, later output not below it). Observed (screen-level jsdom probe on the real ThreadColumn,
fake transport, then `apps/web/src/threads/steerBottom.test.tsx`), two faults in the web timeline projection:

1. Unlogged steer (outbox, then accepted/steering hand-off): an optimistic message, appended after every row
   (`apps/web/src/v1/session-logic.ts` optimistic loop at the end of deriveTimelineEntriesFromVisibleTurnItems), while
   live rows go before optimistic messages (`projectThread.ts` withStreaming appends live rows after logged ones). A
   reasoning stream that starts after the steer shows above it.
2. Logged steer (`input.delivered` as steer): placed at its log position (`projectThread.ts` showInput), while live
   rows always follow every logged row. The steer jumps above the answer that was streaming when it was sent, and that
   answer, finished after the steer line, is logged below it for good.

GOAT 1 (inferred from source at 905c3e48af): every turn item kept the position it got when first seen
(`apps/server/src/orchestration-v2/TurnItemPositionStore.ts`, keepExisting) and a steer took the next one
(`Orchestrator.ts:8195` getNextTurnItemOrdinal), so an item already streaming stayed above the steer whole.

## Decisions
- An item already on screen when the steer was sent stays above it whole, including what it streams after the steer
  (GOAT 1's order; Codex applies a steer at the model's next step, so the reply in flight was written without it).
  Splitting one item's text around the steer was rejected: it would show one reply as two.
- Fix in the projection, not CSS: the thread view notes when each live row and each of this client's steers first
  showed (`apps/web/src/host/firstSeen.ts`, marks `[last line seq, tick]`, live only, capped at 512), and
  `apps/web/src/v1/seam/goat2/timeline/steerOrder.ts` moves, within the steer's run, rows that showed before it above it
  and rows that showed after it below it. Without marks (a reopened view) the log decides: a row logged before the steer
  line is above; one logged after it is above only when its item.startedAt is before the steer line's at.
- In a fork whose inherited history is composed, rows, messages and runs carry ids qualified per source
  (`projectThread.ts` composeGoat2History); the facts are keyed the same way per source (inherited segments and the open
  thread), and an unlogged steer keeps its plain id (review round 1 P1, fixed in the second commit).
- Host and contracts unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_steer_bottom | lane ST | web timeline steer order, PR #4244 | see PR head |

## Verification Proofs
- `vitest run src/threads/steerBottom.test.tsx`: the first 5 tests fail on dea308cda0 sources and pass with the fix; the
  fork test (6th) fails on b3e858a747 and passes with the second commit.
- `vitest run --project browser src/v1/seam/goat2/timeline/steerBottom.browser.test.tsx`: pass; before/after screenshots
  in the PR.
- Unit project over `src/threads src/host src/v1/seam/goat2/timeline src/v1/components/chat`: 181 files, 1154 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `scripts/v1-lift.py --check` (0 problems, no lifted file touched): pass.

## Phone (second PR, branch goat2_steer_bottom_phone, closes #4267)

Observed with `apps/mobile/src/features/threads/steer-order.goat2.test.ts`, which drives the phone's real path end to end
(the GOAT 2 subscription over a host double, each stream item folded the way the mobile store folds it, and the feed the
thread screen draws, `buildThreadFeed`):

1. `projectGoat2Thread` placed a steer at its `input.accepted` line and appended live rows after every logged row, so the
   steer sat above the answer streaming when it was sent.
2. `item.completed` reaches the mobile store as an incremental event. The stream cache gave the finished item the
   engine's ordinal, and the store (`state/orchestrationV2Projection.ts` upsertVisibleTurnItem) re-places a row whose
   ordinal changed among the engine's rows only (user messages are synthetic and skipped), so the finished answer dropped
   below the steer. An item first seen at its completion took its per-turn ordinal (Codex restarts at 0) and landed
   among earlier turns' rows.
3. An input that starts a run was drawn at its `input.accepted` line, so a followup sent during a run (or a declined
   steer that starts the next run) showed inside the earlier run's rows.

Decisions:
- One copy of the rule: marks, facts and the ordering live in `packages/contracts-rs/src/steerOrder.ts` (a dependency of
  both apps/web and client-runtime); the web keeps only its row naming and fork qualification.
- Phone thread state notes first-seen marks on `item_started` and a stream's first text; `projectGoat2Thread` orders
  steers with them, and draws an input that starts a run at that `run.started` line (GOAT 1 and the web do the same).
- The stream cache keeps a live row's ordinal when its item completes, and gives an item first seen at completion the
  next position (GOAT 1's TurnItemPositionStore: positions are fixed when first seen).
- A steer the host took into a running run shows as a steer from `input.accepted` on (the web's hand-off,
  `host/steerHandoff.ts`), never as a hidden queued row: it stays queued only while the run is stopping, the input is
  held, or the engine declined it (pre-PR review round 2 P1). The projection is pure, so the host's own reasons to keep a
  steer queued replace the web's 1.5 s grace timer.

Proofs: the feed test fails 3/3 on 53999655ae sources and 3/3 with only the projection change, passes 3/3 with both;
the accepted-step assertion fails on ebb6bd95a3 (the steer never shows before `input.steering`) and passes after;
client-runtime 449 files, apps/mobile unit+react 800 files, `pnpm -r typecheck`, ratchets, v1-lift, discipline pass.
NOT RUN: GOAT Dev iPhone simulator before/after (no apps/mobile UI code changed; the feed is checked by the test).

## Open Gaps
1. Phone sends: until the host logs it, the phone's own steer is a mobile outbox row at the bottom of the feed. Rows that
   start in that round trip show above it and stay there (no jump). Its birth is the host's `input.accepted`, because the
   outbox and the thread subscription do not share state.
2. A view reopened mid-run gets live snapshot rows after catch-up without marks from before the steer; they stay below
   it unless the engine reports item.startedAt.
3. Phone rows after the steer follow the engine's per-turn ordinals among themselves (tool vs reasoning order), as before.
