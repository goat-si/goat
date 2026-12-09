# v1-lift wave 2: changed-file kinds off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after #4965 (usage number formatting).

## What

The GOAT 2 seam files `apps/web/src/v1/seam/goat2/changes/changesFilterStore.ts`,
`changes/V1ChangesSurface.tsx` and `forge/changesTotals.ts` imported `classifyChangedFile`, `isTestChangedFile` and
`summarizeChangedFiles` from `@goat/shared/changedFileKind` (packages/v1). They now import a local pure helper,
`apps/web/src/v1/seam/goat2/changes/changedFileKind.ts`. Its body is GOAT 1's
`packages/shared/src/changedFileKind.ts` @ `916b5ccc1b2` (unchanged in `packages/v1/shared/src/changedFileKind.ts`
since the lift) with one difference: the kind union and breakdown type are declared locally, so the module has no
packages/v1 import. Lifted v1 files outside `seam/` keep the v1 module through `apps/web/src/v1/aliases.json`.

## Why this domain

`@goat2/client` (`packages/goat2-client/src/exports/`) has no changed-file classifier, and the three importers are
the only seam consumers. The module is pure (no I/O, no settings), so a copy keeps output identical.

## Audit

A-Gate (Codex gpt-6.1-terra, xhigh): no P0/P1. P2 provenance: recorded in `docs/PROVENANCE.md`; no
`scripts/v1-lift.d` entry, because those pin lifted files and the scanner does not cover seam helpers (same as
#4965's `usageNumberFormat.ts`). P2 drift: the test asserts explicit precedence cases (generated > mocks > tests >
docs) and the case-sensitive name rules, besides the parity sweep against the v1 module.

## Verification

At code head `4dd9ea6a69` (the follow-up commit only rewords the test header and this entry), on macOS:

- Vitest `apps/web/src/v1/seam/goat2/changes/` and `forge/`: 76 files, 676 tests passed
  (`changedFileKind.test.ts`: 29 tests).
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`: exit 0.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- C-Gate (Codex gpt-6.1-terra, xhigh) on `4dd9ea6a69`: no P0/P1; the module differs from the v1 file only in type
  declarations, import and comments. Two P3 wording notes fixed in the follow-up commit.

NOT RUN: full web Vitest suite, Playwright/e2e, cross-platform full CI (pure helper move; fast CI covers the PR).
