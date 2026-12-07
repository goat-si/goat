# Re-run all GitHub checks

## Goal
Allow writers to re-run the Actions workflows behind the checks on the pull request head shown in the panel.

## Baseline & audit evidence
Baseline: `f934e678ac193a81045cb828b8c1d9dbf838aafd`. The existing failed-check driver admits runs by repository, PR identity, event and head; the new action retains those boundaries independently. Orca's `src/main/github/client/check/rerun-pr-checks.ts:42-107` at `1ff2ea4ccf43` informed the all-runs endpoint. The implementation adapts the existing GOAT driver, not copied Orca source.

## Decisions
Require a head and writer permission; use two-click confirmation; never retry writes; report partial results as unknown. Unrelated, stale and incomplete workflow runs are excluded.

## Verification proofs
Observed on the working tree: helper test failed first due to missing module and then passed; host handler test failed first with invalid input and then passed; browser confirmation test failed first on missing button and then passed. `node --test apps/forge-helper/test/github-rerun.test.ts apps/forge-helper/test/github-rerun-all.test.ts`: 8 passed. `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrActions.browser.test.tsx` from `apps/web`: 53 passed. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed. `pnpm -r typecheck` and `pnpm check:ratchets`: passed. Screenshot: `gh05-rerun-all.png` in lane scratch, via the demo Playwright run.

## Open gaps
NOT RUN: remaining full cargo gates pending; merge queue is a separate stacked slice.
