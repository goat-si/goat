# 2026-12-08: split MessagesTimeline.logic.ts

Lane `goat2_ts_r5_split_messages_timeline_logic`, base `origin/goat2` `8051f3b8a5`. TS-only structural split, no behavior change.

## What changed

`apps/web/src/v1/components/chat/MessagesTimeline.logic.ts` (2,515 lines) is now a 57-line public entry that re-exports the same 47 names and keeps `deriveMessagesTimelineRowsWithState`. The implementation lives in `apps/web/src/v1/components/chat/messages-timeline/`:

| Module | Lines | Holds |
|---|---|---|
| `types.ts` | 274 | row union, rows input/projection, fold input, image refs |
| `workEntryLabels.ts` | 256 | work entry and thread-read labels, run id of an entry |
| `timing.ts` | 37 | elapsed time and message duration starts |
| `workGroupRows.ts` | 104 | work group ids, expanded group rows, viewed/generated image rows |
| `turnFolds.ts` | 443 | turn folds, superseded attempt folds, retained replies, live subagent cards |
| `visibleEntries.ts` | 88 | entry filtering before rows (delegation rows, superseded reasoning) |
| `turnFoldLookup.ts` | 52 | fold run id lookups by entry |
| `compaction.ts` | 43 | compaction run scan |
| `rowPlacement.ts` | 275 | cloud run card, worktree setup row, trailing assistant meta, copy text join, memory and work-log marks |
| `rowStability.ts` | 231 | stable row reuse and input comparison |
| `deriveRows.ts` | 813 | `deriveMessagesTimelineRows` |

Four blocks of `deriveMessagesTimelineRows` moved verbatim into helpers (`scanCompactionRuns`, `insertWorktreeSetupRow`, `joinRunAssistantCopyTexts`, `markMemoryAndWorkLogRows`); `MessagesTimelineRowsInput` is now an explicit alias with the same fields. `timelineStreamingRows.ts`, `turnThreadTargets.ts` and `seam/components/chat/turnArtifactTargets.ts` import row types from `messages-timeline/types`, which removes their type cycles through the entry.

## Proof (commit `63145a51c6`)

- Line multiset diff against the original: only imports, helper wrappers and the `input.worktreeSetup`/`input.latestRun` parameter rename differ.
- TypeScript export listing of the entry: same 47 names and kinds as before.
- `pnpm --filter @goat2/web typecheck`: pass; `tsc -p tsconfig.v1.json --noUnusedLocals`: no findings in touched files.
- `apps/web` `pnpm test`: 810 files, 5,546 passed, 1 skipped.
- `pnpm run check:ratchets`: pass; `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Independent review (Codex `gpt-6.1-terra`, xhigh): PASS, no findings.

NOT RUN: Rust builds (not touched; lane rule to save disk), full cross-platform CI.
