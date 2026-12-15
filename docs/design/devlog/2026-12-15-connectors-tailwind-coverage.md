# Restore Tailwind coverage for Settings connectors

## Reproduction

On clean `origin/goat2` at `5e7616dbb667` with dependencies installed,
`node apps/web/scripts/check-web-flat.mjs` exited 1 on the three connector views
from #6032 (`344f96a0a0`). The coverage test at
`apps/web/scripts/check-web-flat.test.mjs:176` failed with the same three paths.
The other ten tests passed.

## Fix

At the baseline, `apps/web/postcss.config.js:43-45` adds a Tailwind source for
each lifted or seam file. The three GOAT 2 components were absent from both lists.
Commit `69f0642e2739` registers them in `apps/web/v1-lift-manifest.json:2029-2031`
as seam files. The coverage checker, known gaps and test expectations are unchanged.

## Verification

- The checker exited 0 and `node --test apps/web/scripts/check-web-flat.test.mjs`
  passed all 11 tests with no skips. The connector component suite passed 5/5.
- Comparing the checker's `--tailwind-selectors '[]'` output in separate processes
  showed 16 new selectors and no removals. All 16 were present in the Web build.
- Chromium rendered the hub with an approval and a 12-entry catalog using synthetic
  data in light and dark themes. At an 800 × 980 viewport the account row gained
  36.75 px of left padding, the long connector name truncated at 200 px, the approval
  badge gained its 172 px limit and the catalog panel gained its 666.4 px height limit.
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:i18n`,
  `pnpm --filter @goat2/web build` and `node apps/web/scripts/check-entry-bundle.mjs`
  exited 0. The entry measured 1,425,306 bytes gzipped.
- NOT RUN: release-wide CI, reserved for the release cut.
