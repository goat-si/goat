# Usage chart: Line mode stacked vertically (2026-12-11)

Owner request: the Usage page token chart's Line mode stacks providers vertically, like the bars; everything else
stays as it was (per-bucket values, tooltip, legend, axis, ranges, Bar mode).

## Change

- `apps/web/src/usage/UsageDailyChart.tsx`: `stackedSmoothLinePaths` draws line k at the sum of providers 0..k.
  Each provider's own band is smoothed with the existing monotone cubic (Fritsch-Carlson) and the curves are added
  (Bezier control points are linear), so every line lands on the stacked total at each reading and never dips below
  the line beneath it between readings. Hover points sit at the stacked height. One provider draws the same curve as
  before; `smoothLinePath` is folded into the new function.
- The Y axis already scales to the stacked column total (it did for bars), so nothing clips.
- Line mode also sizes the Y axis to the smoothed stacked top (`stackedCurvePeak`, exact cubic extremes): bands that
  each stay within their readings can sum to a curve that bends above the tallest column between readings (bands
  [50,20,50,20] + [10,0,50,70] peak at 103.84 against a tallest column of 100), and the line would leave the plot.

## Review

- Independent review (Codex gpt-6.1-terra, high) of `a3ca850057`: approve, no P0/P1. One P2 (stacked top above the
  axis between readings) fixed in this branch with a regression test that failed first (unit peak and rendered line).

## Proofs (branch `goat2_feat-usage-cumulative-stacked-chart`)

- RED first: `apps/web/src/usage/usageFleetLedger.test.tsx` "stackedSmoothLinePaths" (no-crossing sampling, stacked
  knots, rendered Line mode with two providers) failed on the base chart, passes now; `vitest run src/usage
  src/components/usage`: 18 files, 94 tests passed.
- `apps/web/e2e/usage-tokens-fleet.spec.ts`: the hourly Claude line is never below the Codex line at any hour; fails on
  the base chart in light and dark, 4/4 pass now. Before/after light and dark captures of 1D Bar, 1D Line, 7D Line.
- `pnpm -r typecheck` exit 0, `pnpm check:ratchets` exit 0, `pnpm run check:i18n` 0 problems (no new strings),
  `node scripts/check-discipline.ts` 0 findings.

