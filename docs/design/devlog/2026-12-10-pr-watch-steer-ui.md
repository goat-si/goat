# PR watch steers as one folded event row (web, desktop, mobile)

Owner report 2026-12-10: pull request watch updates showed as giant right-aligned "Steer" user bubbles on the phone and
the desktop, with the agent's instructions and "(", the link and ")" on lines of their own.

## Audit

- `crates/goat2-host-core/src/core/pr_watch.rs` (read only, unchanged) sends three texts: `Update on pull request #N
  (url), which GOAT is watching for you:` with `- ` event lines and `  - ` detail lines (checks passed, checks failed
  with links, new comments, conflict, rebase, merge queue removal, workflow approvals, no checks, earlier retained
  context, the 10 comment-only stop), `Pull request #N (url) was merged|closed, so GOAT stopped watching it.`, and the
  closing PROGRESS_NOTE. `core/pr_watch/batch.rs` joins several under `Updates on N pull requests GOAT is watching for
  you, oldest first:` with one shared closing note.
- They are stored as `InputSource::System` text with client request id `pr-watch:...`. A thread replayed from a
  checkpoint keeps only the text (the fold's queued and steered inputs carry no request id), so clients parse the text.
- Web: a system input became a raw `system_notice` line; the engine's echo of it became a user bubble with the Steer
  marker. Mobile: the projection makes every input a user message (`createdBy: "system"`), drawn as a user bubble.

## Change

- `packages/goat2-client/src/prWatchWake.ts`: pure, Hermes-safe parser and summary (`parsePrWatchWake`,
  `summarizePrWatchWake`, `freshPrWatchEvents`); anchored on the host's exact headers so a person's message that
  mentions a pull request is left alone.
- Web: `apps/web/src/v1/seam/components/chat/PrWatchEventRow.tsx` (one `WorkLogRow` line, opens to `#N` links with a
  status badge, failing check and comment links, earlier context), routed from `UserMessageContent` (adapted lift
  hash updated in `scripts/v1-lift.d/timeline.txt`) and from `projectThread.ts` for a system input, so both paths draw
  the same row. Strings in `apps/web/src/i18n/translations/*/prWatch.json`.
- Mobile: `apps/mobile/src/features/threads/thread-feed/PrWatchEventRow.tsx` and `prWatchLabels.ts`, routed first in
  `renderMessageEntry.tsx`; strings in all 9 catalogs.

## Review round 1 (A-Gate BLOCK, C-Gate PASS) and fixes

- P1: comment bodies were read as more update syntax, and the closing note was cut wherever it first appeared. Now a
  comment's `- ` lines stay in the comment unless they are one of the host's own event sentences, a new comment starts
  only while the announced count is not reached, and the closing notes are stripped only as a suffix.
- P2: the read-failure stop (`core/pr_watch/reads.rs`) is parsed (status "stopped"); a merge queue reason is kept,
  also over several lines, and shown; "required" checks and the minutes without checks are named; comments are no
  longer clamped; only messages GOAT created (`createdBy: "system"`) are read, and both projections give the engine's
  echo of a system input that marker (web `projectThread.ts`, mobile
  `packages/v1/client-runtime/src/goat2/threadProjection.ts`).
- Not changed: an idle update that starts a turn no longer offers the user bubble's revert control (a revert to before
  GOAT's own event is not a person's action); the queued-input banner still shows a waiting update's raw first line.

## Verification

- `@goat2/client` parser tests (red without the module, then 11 pass); web `PrWatchEventRow.test.tsx` (4 of 5 red
  without the routing, 5 pass) and a `projectThread.test.ts` case (red, then pass); mobile label and row tests.
- After round 1: 7 new parser cases, a web echo projection case and a mobile echo projection case, each red on the
  previous code; client-runtime suite 467 files, mobile 847 files, web unit 900 files and the e2e spec all pass.
- Web and mobile typecheck, `@goat2/client` typecheck, mobile `pnpm run test` (847 files incl.
  `hermesRuntimeSafety.test.ts` and the catalog contract), web unit suite (one unrelated timeout under load in
  `timelineEmbeds.test.tsx`, passes alone), `pnpm check:i18n` 0 problems, `v1-lift.py --check` 0 problems,
  `check-discipline` 0 findings, `pnpm check:ratchets` green for this change (`file-lines-over-1000` already fails on
  the base for six untouched files).
- `apps/web/e2e/pr-watch-steer.spec.ts`: the real host lines for a batch steered into a running turn plus the
  engine echo, light and dark; fails on the base, passes on the change.
- NOT RUN: iOS Simulator screenshot (this Linux machine has no Xcode); web browser-project Vitest run beyond the e2e.
