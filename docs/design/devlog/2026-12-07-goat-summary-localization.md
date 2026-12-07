# GOAT summary localization

## Goal
Localize GOAT orchestration work summaries in all supported catalogs while preserving English output.

## Baseline and proof
- Baseline: `origin/goat2` at `102a48ff14b656b30ad57195469bafd02ed5d60e`.
- Regression commit: `52eab9be22ce74b436e04d4e285281d09c1a43e4`.
- Observed: `pnpm --filter @goat2/web exec vitest run --project unit src/v1/seam/goat2/timeline/workSummary.runtime.test.ts` produced 10 failures and 1 pass. The new Korean and Russian cases received English GOAT summaries.
- `scripts/disk-preflight.sh` passed and `pnpm install --frozen-lockfile` completed.

## Result (UX audit R1b)
- Every GOAT orchestration tool other than browser and device reads one catalog phrase in the non-English path
  (`ux.runtime.goat.<action>`, 100 actions, count-neutral "phrase: {count}" so no language needs plural agreement),
  and a call that did not go through is framed by `ux.runtime.goat.tried`. Done or tried is read from GOAT 1's English
  label for the same calls ("Tried to …", "Could not …"), so the builder's own rules (a lost Bot-home claim, refused
  review guides) still decide. Browser and device keep their plural keys from #4193. English never takes this path.
- `src/i18n/workSummary.ts` `workSummaryGoatAction`; `client-runtime/src/work-log/presentation.ts`
  `localizedGoatSummary` takes an optional `goatAction`; `MessagesTimeline.logic.ts` passes it.
- Proof: the regression file after rewriting its expectations to the final phrasing: 10 failed / 1 passed with the builder
  unchanged, 11 passed after; with `src/i18n/workSummary.test.ts` 15 passed.
