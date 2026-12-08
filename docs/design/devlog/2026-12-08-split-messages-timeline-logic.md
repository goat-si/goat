# 2026-12-08: split MessagesTimeline.logic.ts

Lane `goat2_ts_r5_split_messages_timeline_logic`, base `origin/goat2` `8051f3b8a5`. TS-only structural split, no behavior change.

## What changed

`apps/web/src/v1/components/chat/MessagesTimeline.logic.ts` (2,515 lines) is now a 57-line public entry that re-exports the same 47 names and keeps `deriveMessagesTimelineRowsWithState`. The implementation lives in `apps/web/src/v1/seam/goat2/timeline/messages-timeline/`:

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

Four blocks of `deriveMessagesTimelineRows` moved verbatim into helpers (`scanCompactionRuns`, `insertWorktreeSetupRow`, `joinRunAssistantCopyTexts`, `markMemoryAndWorkLogRows`); `MessagesTimelineRowsInput` is now an explicit alias with the same fields. `seam/components/chat/turnArtifactTargets.ts` imports row types from `messages-timeline/types`; the lifted `timelineStreamingRows.ts` and adapted `turnThreadTargets.ts` keep their recorded bytes.

## v1 lift registration (PR #4559 Repo Hygiene fix)

`MessagesTimeline.logic.ts` is an adapted GOAT 1 lift, so the split follows the `split:` pattern of #4558: the folder lives under `apps/web/src/v1/seam/`, `scripts/v1-lift.d/timeline.txt` records the new adapted SHA-256 and a `split:` line pinning the folder, and `docs/v1-lift-inventory.md` is regenerated. The moved code was outside the code budget at its lifted path; `scripts/lib/ratchet-source.ts` now exempts a split folder only when it is listed in `LIFT_SPLIT_SEAM_FOLDERS` and pinned by a `split:` line (same rule as `MIGRATED_LIFT_SEAM_FILES`), so `non-null-assertions` stays 320/320.

## Proof (commit `63145a51c6`)

- Line multiset diff against the original: only imports, helper wrappers and the `input.worktreeSetup`/`input.latestRun` parameter rename differ.
- TypeScript export listing of the entry: same 47 names and kinds as before.
- `pnpm --filter @goat2/web typecheck`: pass; `tsc -p tsconfig.v1.json --noUnusedLocals`: no findings in touched files.
- `apps/web` `pnpm test`: 810 files, 5,546 passed, 1 skipped.
- `pnpm run check:ratchets`: pass; `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Independent review (Codex `gpt-6.1-terra`, xhigh): PASS, no findings.

NOT RUN: Rust builds (not touched; lane rule to save disk), full cross-platform CI.
