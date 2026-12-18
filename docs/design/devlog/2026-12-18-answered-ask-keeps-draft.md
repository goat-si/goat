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

NOT RUN: Rust checks (no Rust change), mobile simulator run, before and after screenshots.

## Open Gaps
- Mobile while the question is still open: the mobile fold has no open-request set. A non-blocking ask whose run
  settled before the answer still folds the draft until the answer arrives (#6048 on mobile). The next step is to
  pass the open request ids into `deriveThreadFeedPresentation` as web does.
- A `decision` ask writes no `user_input_request` item on web, so there is nothing to anchor the draft to. That is
  unchanged from #6052.
- Fork threads: as in #6052, a question inherited from a parent thread is not matched by `runId/itemId`.
