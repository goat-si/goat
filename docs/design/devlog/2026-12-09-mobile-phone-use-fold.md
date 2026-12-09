# Mobile phone use fold

## Goal
On Mobile, the tool calls an agent makes with phone use / `goat_screen_run` fold into the normal
collapsed tool group once they finish. Each step is a one-line row; its screenshot appears only after
the person taps the row. A step that is still running keeps its live view card.

## Baseline & Audit Evidence
Baseline `origin/goat2` fa78adffd9 (2026-12-09).

- Reported (owner, 2026-12-09): on Mobile every phone use tool call stays open and every step's
  screenshot stays expanded in the timeline.
- Inferred from code at fa78adffd9: f212607ef7 added `hasScreenCellImages(item)` to
  `itemIsProminent` in `apps/mobile/src/lib/threadActivity.ts`. Prominent activities are flushed as
  their own group (`apps/mobile/src/lib/threadActivityGroups.ts`) and stay outside the completed run
  fold, live fold and zen visibility. In `apps/mobile/src/features/threads/thread-work-log.tsx` a
  screen cell with images set `inlineScreenCell`, which made the row non-expandable, and
  `apps/mobile/src/features/threads/threadComputerUseEntry.tsx` rendered `ThreadScreenCellCard` with
  its screenshots even while collapsed. Phone use runs through `goat_screen_run`, so every step hit
  this path.

## Decisions
- Only a running screen cell that already has a screenshot stays prominent
  (`isRunningScreenCellWithImages`), so live view keeps working; completed cells group and fold
  like other tool calls (this lane, 2026-12-09).
- A collapsed completed cell with screenshots shows a monochrome `photo` glyph, hidden from
  accessibility, in the row's trailing slot; no new copy, so no i18n catalog change.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile-phone-use-fold` | mobile phone use fold thread | `apps/mobile/src/features/threads`, `apps/mobile/src/lib` | 45bbd48e21 (2026-12-09) |

## Verification Proofs
On 45bbd48e21:

- Red first: the new tests in `threadActivity.test.ts`, `threadComputerUseEntry.test.tsx` and
  `thread-work-log.screenCellFold.test.tsx` failed before the fix (screenshot steps prominent,
  collapsed card rendered, rows not expandable) and pass after it.
- `apps/mobile` `pnpm run test` -> 844 files, 8092 passed, 1 skipped (includes
  `hermesRuntimeSafety.test.ts`).
- `apps/mobile` `tsc --noEmit` -> exit 0.
- `pnpm check:ratchets` -> pass; `python3 scripts/v1-lift.py --check` -> 0 problems;
  `node scripts/check-discipline.ts` -> 0 findings.

NOT RUN: Hermes Release build on the `GOAT Dev iPhone` simulator with a PR screenshot (needs a Mac
with Xcode).

## Open Gaps
- P1 for landing: the PR Evidence check needs a simulator screenshot of the head
  (`scripts/pr-evidence-upload.sh`), captured on a Mac with Xcode.
