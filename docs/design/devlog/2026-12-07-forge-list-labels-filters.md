# Forge list labels and filters

## Goal
Carry bounded labels in pull request list rows and apply author and draft filters before pagination.

## Baseline & audit evidence
Baseline `999b1986ac63c8ab3b6ae7eeade42b67607bc2db`. The helper summary mapper omitted listing labels; the web requested them separately. Cursor scope did not include author or draft.

## Active branch
`goat2_forge_gh17_list_labels`, work in progress on the baseline above.

## Verification proofs
- `node --test apps/forge-helper/test/summary-labels.test.ts`: failed before the mapper change; passed after it.
- `node --test apps/forge-helper/test/list-cursor.test.ts`: the new author/draft cursor test failed before implementation.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: passed.
- `pnpm --filter @goat2/forge-helper typecheck`: passed.
- `cargo test -p goat2-host-forge`: 373 passed.
- `cargo test -p goat2-host --test forge_wiring`: 66 passed.
- `pnpm -r typecheck` and `pnpm check:ratchets`: passed before the latest schema and demo fixture edits.
- `node --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts` from `apps/forge-helper`: 40 passed, including fake transport label propagation. The new fake transport test was not run before the implementation.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PullsScreen.browser.test.tsx` from `apps/web`: 1 passed; the new assertions were not run before the implementation.
- Playwright demo screenshot: 1 passed, shows labels in the list and the opened detail.

## Open gaps
The feature is not yet complete. Schema regeneration remains, as do author/draft filtering and its cross-version capability.
NOT RUN: failing-first host and browser assertions; remaining gates.

## Label review follow-up
Azure list labels may have no color. The fake Azure list regression failed with an empty list before the fix and passed with a null color afterwards; helper and host validation preserve null while still rejecting malformed colors. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests before the integration merge.

On the integration merge, `cargo test -p goat2-contracts --test generated` found the newly merged `PullRequestActionMcpResult` schema stale because it embeds the changed summary. Regeneration and the required-nullable label schema test passed; the schema rejects malformed colors. `pnpm check:ratchets` reported `rust-file-lines-over-1000` 251 / 250; comparing all changed Rust file line counts to the integration base showed no threshold crossings, and the ratchet configuration was unchanged.
