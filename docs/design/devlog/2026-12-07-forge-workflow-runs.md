# GitHub workflow runs

## Goal
Show GitHub Actions runs on a pull request head and load each run's jobs on demand.

## Baseline and decisions
Base: `735bd9ef7a50c75b92224d0a968b5ee4078f91ea`. The helper checks the PR identity and current head, restricts each run to the requested repository and head, and checks that identity again before loading jobs. Reads use the pinned REST credential, quota policy, and redirect refusal. The host and provider capabilities gate the panel. Run and job counts are bounded to 30 and 50.

The jobs read follows the design of Orca `src/main/github/client/check/get-pr-check-details.ts:86-161` at `1ff2ea4ccf43`; GOAT's implementation is new and recorded in `docs/PROVENANCE.md`.

## Verification
- `node --test test/github-workflow-runs.test.ts test/pr-reads.test.ts` (from `apps/forge-helper`): 9 passed. The initial list test failed first with `ERR_MODULE_NOT_FOUND`; the jobs, wire and malformed-response tests were added after implementation.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/WorkflowRuns.browser.test.tsx` (from `apps/web`): 1 passed. Not run before implementation.
- `cargo test -p goat2-host-forge workflow_runs_travel_through_scoped_service`: 1 passed. Not run before implementation.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `pnpm -r typecheck` and `pnpm check:ratchets`: passed before the final demo provider fixture and UI text changes; rerun required.
- `cargo fmt --check`: passed.
- `cargo test -p goat2-host --test forge_wiring pr_reads_dispatch_over_websocket_and_reject_outside_cwd`: 1 passed. The new case was not run before implementation.
- `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-core -p goat2-host-peer -p goat2-host-ports -p goat2-host-ws --all-targets -- -D warnings`: passed.
- Playwright demo screenshot: one test passed after adding demo provider data; temporary spec removed.

NOT RUN: final typecheck and ratchets, full touched-crate tests and other seam suites. `cargo test -p goat2-host-forge -p goat2-contracts` was interrupted while compiling because the one-minute load rose above the machine's core count.

## Open gaps
GH-25 cancellation is a separate stacked slice.

## Review follow-up
Merged `origin/goat2` at `b2456a140dbf795bd76be19c178782620aff1e30`; preserved viewed-files reads and migrated strings to the split locale catalogs. GitHub's `total_count` now drives a truncation flag for the 30-run and 50-job limits, displayed in the panel. `node --test test/github-workflow-runs.test.ts test/pr-reads.test.ts`: 10 passed. The browser disclosure test passed and checks both truncation messages. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed; `cargo test -p goat2-host-forge workflow_runs_travel_through_scoped_service`: 1 passed. NOT RUN: full suites on the merged base; final web typecheck and ratchets are running.
