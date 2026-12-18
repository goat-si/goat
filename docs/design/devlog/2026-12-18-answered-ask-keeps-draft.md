# Answered request.ask keeps the draft it was about (#6296)

## Goal
When an agent writes a draft and then asks about it with `request.ask` (for example "Looks good / I have edits"), the
draft stays readable in the timeline after the person answers, beside the answered question, on web and on mobile.
Follow-up to #6048 / PR #6052, which kept it readable only while the question was open.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `f33db24edf` (2026-12-18).
- Reported: issue #6296 (Windows Nightly, Claude threads). Choosing "I have edits" moved the draft into the collapsed
  work-duration row. Only the short final reply stayed inline.
- Inferred from reading code, confirmed by the fail-first tests below:
  - The host writes a `request.ask` question as a `user_input_request` item, then `request.opened` naming that item
    (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/attachments_requests.rs`, `crates/goat2-host-ports/src/bot/asks.rs`
    `question_item`). The item has no answer field. The answer arrives as `request.resolved` with outcome `answered`.
  - Web: `apps/web/src/timeline/projectThread.ts` tracks only open request ids. `request.resolved` removes the id and
    records the answer nowhere the fold reads. `turnFolds.ts` `pendingQuestionIsOpen` kept the preceding message only
    while the id was open and returned false for any question with a stored `questionAnswer`. So an answer, whether
    a log line or a stored `questionAnswer`, folded the draft again. #6052 chose that behavior on purpose ("answered
    questions fold the message again").
  - Mobile: `packages/client-runtime/src/state/threadRequests.ts` `createQuestionHistoryProjector` stamps
    `questionAnswer` on an answered item, and `apps/mobile/src/lib/threadActivity.ts` `deriveThreadFeedRunFolds`
    keeps that answer card visible. The mobile fold had no rule for the message before a question, so it hid the draft
    and left the answer card on its own.

## Decisions
- An answered question keeps the nearest settled assistant message before it outside the work fold, using the same
  walk as #6052 (it stops at an earlier question, a user message, another attempt, and the steer before its segment, and
  a tool between them still folds). This is issue approach 1.
- The draft stays visible for good, not only until the next turn: the answered question card already never folds,
  and the draft is what that answer refers to. Dismissed, cancelled and expired questions (no answer) fold it as before.
- Web reads an answer from either a stored `questionAnswer` or a `request.resolved` outcome `answered`
  (`ProjectedThread.answeredRequestIds`, keyed like `openRequestIds`). It is passed through the same path as
  `openRequestIds` (row derivation, find fold lookups, `V1ThreadTimeline`).
- Mobile reads an answer from `questionAnswer` (its projector already sets it from `request.resolved`).
- Review round 1 (Codex `gpt-6.3-astra`, high) found a P1. A fresh replay with `foldSettledTurns` (web and mobile
  subscribe that way) left the draft out once a later turn existed, because `crates/goat2-host-ws/src/ws/replay_fold.rs`
  drops commentary from settled turns. The host fold now keeps the nearest assistant message before a question item
  whose request is open or answered in the replay, with the same walk. The web demo host's copy
  (`apps/web/src/host/fake-host/fakeFold.ts`) follows it. This also closes the replay limit #6052 listed for open
  questions.
- The same review found a P2: a fork kept only its own answered ids. `composeGoat2History` now collects every
  source's answered request ids, and the fork projection passes them on (`forkHistoryProjection.ts`).
- Review round 2 reported 0 P0 and 0 P1. Its P2 and P3 findings are fixed here:
  - the host fold (and its TS copy) keys the item-to-request fallback by run and item, so a reused item id in a later
    run cannot take over an earlier answer;
  - only a steer the engine accepted splits the walk, since the timeline shows no declined or refused steer;
  - fork composition also adds the qualified form of each `runId/itemId` answered key;
  - the fork test uses unique sequence numbers and checks the rendered draft.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this PR branch | GOAT thread for #6296 | web + mobile fold | see PR (2026-12-18) |

## Verification Proofs
On the PR head, from `apps/web` / `apps/mobile`:
- Fail-first: before the fix, `pnpm exec vitest run --project unit src/timeline/messages-timeline/turnFolds.test.ts`
  failed 5 tests (draft folded after an answer), and `pnpm exec vitest run src/lib/threadActivity.runFolds.test.ts`
  failed 2. After the fix both pass (25/25 and 6/6).
- `pnpm exec vitest run --project unit src/timeline src/components/chat/MessagesTimeline` (web): 70 files, 523 tests passed.
- `pnpm exec vitest run src/lib src/features/threads` (mobile): 2614 tests passed. 6 files that import `@effect/vitest`
  fail to load the same way on the baseline (`Cannot read properties of undefined (reading 'config')`).
- `pnpm --filter @goat2/web typecheck` and the mobile package `typecheck` (`tsc --noEmit`): exit 0.
- `pnpm lint:oxlint`: exit 0. `pnpm check:ratchets`: exit 0, every ratchet PASS, no baseline lowered.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `git diff --check origin/goat2...HEAD`: clean.

- Host: `cargo test -p goat2-host-ws --lib replay_fold`: 13 passed. The 2 round-1 keep tests failed before the host
  change. The 2 round-2 tests (declined or refused steer, reused item id) failed on the round-1 fold.
  `cargo fmt -p goat2-host-ws --check` is clean, and `cargo clippy -p goat2-host-ws --all-targets -- -D warnings`
  reports no warnings.
- Web replay and fork: the new `turnFolds.test.ts` replay test fails without the `fakeFold.ts` change, and the new
  `projectThread.test.ts` fork test fails without the `forkHistoryProjection.ts` change, and its qualified-key case
  fails without the qualified keys in `composeGoat2History`. All pass with them.
- Web `src/timeline`, `MessagesTimeline` and `src/host/fake-host` tests: 72 files, 528 tests passed.

NOT RUN: mobile simulator run, before and after screenshots, `cargo test --workspace`.

## Open Gaps
- Mobile while the question is still open: the mobile fold has no open-request set. A non-blocking ask whose run
  settled before the answer still folds the draft on the phone until the answer arrives (#6048 on mobile). The host
  replay now sends the draft, so the next step is to pass the open request ids into `deriveThreadFeedPresentation`
  as web does.
- A `decision` ask writes no `user_input_request` item on web, so there is nothing to anchor the draft to. That is
  unchanged from #6052.
- Fork threads: an inherited answered question matches by its request id or by its qualified run and item. Open
  questions inherited from a parent still fold, as in #6052.
