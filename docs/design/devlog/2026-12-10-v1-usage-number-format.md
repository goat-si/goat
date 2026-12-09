# Part 3 v1-lift: usage seam number formatting off `packages/v1`

## Goal
The GOAT 2 usage seam (`apps/web/src/v1/seam/goat2/usage/`) stops importing `@goat/shared/usageFormat`
(`packages/v1/shared/src/usageFormat.ts`) for its four number formatters. No product or test behavior change,
zero `v1-lift` violations.

## Baseline & audit evidence
- Base `origin/goat2` `d0ae3f4e67` (#4951). `python3 scripts/v1-lift.py --check` -> `1571 lifted, 228 bridges,
  68 externals, 0 problems`.
- Every `@goat/contracts`, `@goat/shared` and `@goat/client-runtime` import in `apps/web/src` lives under
  `apps/web/src/v1/`. Lifted files there are pinned to v1 bytes by the lift, so only GOAT 2 seam files
  (`apps/web/src/v1/seam/goat2/**`) can change.
- No name the GOAT 2 seam imports from `packages/v1` is exported by `@goat2/client` (`packages/goat2-client/src/index.ts`).
  The seam names that `@goat2/contracts-rs` also generates (`ThreadWorkspaceStatus`, `ThreadWorkspaceRestoreResult`,
  `StorageCleanup*`, ids) are Effect Schemas the seam decodes with, or brands that flow into lifted v1 code, so swapping
  them would drop runtime validation or change types: out of a zero-change slice.
- `@goat/shared/usageFormat` is not bridged (`apps/web/src/v1/aliases.json` maps it straight to
  `packages/v1/shared/src/usageFormat.ts`; no `workspace-bridges.json` or `scripts/v1-lift.d` entry), so the app runs
  that file as-is. Its `formatCount`, `formatTokens`, `formatUsd` and `formatPercent` are pure `Intl`/arithmetic
  functions; besides the two `en-US` formatters they need only the private `trim` helper and `TOKEN_SUFFIXES`
  (`formatTokens`), and no contract or other v1 module.

## Plan
- Add `apps/web/src/v1/seam/goat2/usage/usageNumberFormat.ts` with those four functions, `trim`, `TOKEN_SUFFIXES`
  and the two `en-US` formatters, byte-identical to the v1 source at `d0ae3f4e67`.
- Point the five seam files at it: `TokensCostView.tsx`, `UsageHeader.tsx`, `AccountQuotaDistribution.tsx`,
  `V1UsageScreen.tsx`, `ModelPricesDialog.tsx`. Their other v1 imports (contract types, `@goat/shared/usageMerge`)
  stay. Lifted usage files (`v1/components/usage/*`) keep importing v1 unchanged.
- `usageNumberFormat.test.ts`: the v1 edge cases (unit rollover `999_999 -> 1M`, negative values, `>99.9%`/`<0.1%`
  clamps, rounding of counts, USD cents) with literal expectations.
- Not touched: `scripts/ratchets.json`, `apps/web/src/host/client.ts`, `packages/goat2-client/src/index.ts`,
  `apps/web/src/{notifications,settings,visualize}/`, `apps/desktop`, `apps/mobile`, `scripts/v1-lift.d`.
- No visual change: the same strings render, so the PR carries `ui-screenshot-waived` per the task brief.

## Reviews
- A-Gate (Codex gpt-6.1-terra, xhigh): PASS, no P0/P1; its P2 (name `trim` and `TOKEN_SUFFIXES` as dependencies) is folded in above.
- C-Gate (Codex gpt-6.1-terra, xhigh) on 751705dec7: PASS, no P0/P1; P3 (record the results here) done.

## Verification proofs
Observed on branch `goat2_v1_usage_number_format` at 751705dec7 (base d0ae3f4e67):
- `vitest` on `apps/web/src/v1/seam/goat2/usage/` -> 13 files, 52 tests passed (includes the new `usageNumberFormat.test.ts`).
- A temporary parity test (not committed) compared the local helpers with `@goat/shared/usageFormat` on about 5,000
  values (edge cases, negatives, NaN, Infinity, random magnitudes up to 1e16, percent digits 0-2): all equal.
- `python3 scripts/v1-lift.py --check` -> `1571 lifted, 228 bridges, 68 externals, 0 problems`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`.
- `pnpm check:i18n` -> 0 missing keys, 0 problems, 0 new hard-coded text.
- `pnpm check:ratchets` -> exit 0 (no ceiling changed; `scripts/ratchets.json` untouched).
- `pnpm --filter @goat2/client test` -> 83 files, 695 tests passed.
- `pnpm -r typecheck` -> exit 0.

NOT RUN: full web unit and browser suites; Playwright screenshots (no visual change, the same strings render).
