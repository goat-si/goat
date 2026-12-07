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

## Open Gaps
1. Phone (`packages/v1/client-runtime/src/goat2/threadProjection.ts`, used by apps/mobile) has its own ordering with the
   same shape (inputs sorted by their `input.accepted` seq, live rows appended after every logged row), so a steer can
   still sit above an answer that was streaming on the phone. Inferred from code; NOT RUN on the phone. Next: the same
   marks in the phone thread state and the same reorder before ordinals are assigned, plus GOAT Dev iPhone before/after.
2. A view reopened mid-run gets live snapshot rows after catch-up without marks from before the steer; they stay below
   it unless the engine reports item.startedAt.
