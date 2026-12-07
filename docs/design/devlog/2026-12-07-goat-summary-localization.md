# GOAT summary localization

## Goal
Localize GOAT orchestration work summaries in all supported catalogs while preserving English output.

## Baseline and proof
- Baseline: `origin/goat2` at `102a48ff14b656b30ad57195469bafd02ed5d60e`.
- Regression commit: `52eab9be22ce74b436e04d4e285281d09c1a43e4`.
- Observed: `pnpm --filter @goat2/web exec vitest run --project unit src/v1/seam/goat2/timeline/workSummary.runtime.test.ts` produced 10 failures and 1 pass. The new Korean and Russian cases received English GOAT summaries.
- `scripts/disk-preflight.sh` passed and `pnpm install --frozen-lockfile` completed.

## Open work
The regression is intentionally red. Implement localization for every GOAT action, preserve counts and interpolated data, update the nine catalogs, provenance and lift hashes, then run the requested gates.

NOT RUN: pass-after tests, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2`, and `GOAT2_WEB_PORT=5815` web e2e `ux-runtime-i18n.spec.ts`.
