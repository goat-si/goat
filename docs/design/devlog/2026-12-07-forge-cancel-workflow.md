# Cancel a GitHub workflow run

## Goal
Allow a writer to cancel a queued or running workflow on the current pull request head after a two-click confirmation.

## Baseline and decisions
Stacked on `933b9f7c1d`. The host refreshes capabilities and viewer permission before every write, checks the requested head and fences the credential. The helper reads the run with the pinned credential and refuses mismatched repository, head, branch, head repository, PR association, ID, or state before issuing one non-replayed cancellation request. Uncertain outcomes use the existing write outcome path.

## Verification
- `node --test test/github-cancel-run.test.ts` from `apps/forge-helper`: 5 passed. Its first test failed first with `ERR_MODULE_NOT_FOUND`.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/WorkflowRuns.browser.test.tsx` from `apps/web`: 3 passed; cancel tests not run before implementation.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/forge-helper typecheck`: passed.
- `pnpm -r typecheck`: passed before the final permission-scope key change; the focused web typecheck passed after it.
- `pnpm check:ratchets`: passed after the final cancellation status text change.
- `cargo test -p goat2-host-forge -p goat2-contracts`: passed, including 324 forge unit tests and the cancel host-handler tests.
- `cargo test -p goat2-host --test forge_wiring`: 63 passed.
- `cargo fmt --check`: passed.
- `cargo clippy -p goat2-contracts -p goat2-host-forge --all-targets -- -D warnings`: passed.
- Playwright demo confirmation screenshot: 1 passed; temporary spec removed.

NOT RUN: the three seam suites and independent review. A previous full cargo test run was interrupted during compilation after the machine load exceeded its 16-core limit.

## Open gaps
Independent review and the three seam suites remain for the landing lane.

## Review follow-up
Merged the GH-24 review-fix branch. Cancellation now admits only `push`, `pull_request`, and `pull_request_target`, matching `github-rerun.ts` association rules. Scheduled, manual, release, wrong-repository, wrong-branch and other-PR runs are rejected before the write. `node --test test/github-cancel-run.test.ts test/github-workflow-runs.test.ts test/pr-reads.test.ts`: 16 passed. The workflow browser suite: 3 passed. Helper and web typechecks and `pnpm check:ratchets` passed. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed. NOT RUN: full Rust suites on this merged base; the one-minute load exceeded the 16-core limit before starting the focused host gate.
