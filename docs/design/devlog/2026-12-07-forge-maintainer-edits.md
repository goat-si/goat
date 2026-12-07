# GitHub maintainer edits

## Goal
Allow the author of an eligible fork pull request to change maintainer access from the PR menu.

## Baseline & audit evidence
- Baseline: `999b1986ac63c8ab3b6ae7eeade42b67607bc2db`.
- GOAT 1 `packages/source-control-github/src/server/GitHubPullRequestProvider.ts:772-785` and `apps/web/src/components/pullRequest/PullRequestActionsMenu.tsx:164-204,291-315` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` pass the setting through the PR update and show a checkbox with its workflow-secrets warning.
- The vendored GitHub read computes eligibility from PR state, cross-repository status, author identity, user-owned head repository, and existing head ref. The host update already checks the edit and maintainer permissions independently.

## Decisions
Carry both optional values through the existing detail read. Gate the checkbox on eligibility, the host method, capability, viewer permission and source-control write scope. Do not retry a write; invalidate and reread after success or uncertain outcome.

## Verification proofs
- Failing first: fake GitHub detail test expected `false`, received undefined; host detail validator rejected the new keys; browser control was absent.
- `node --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts` (from `apps/forge-helper`): 41 passed.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrActions.browser.test.tsx` (from `apps/web`): 43 passed, including eligibility, update and unknown outcome.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `pnpm check:ratchets`: passed after correcting catalog layout and Korean terminology.
- Demo Playwright screenshot: passed, with demo write capability unavailable and the toggle disabled.
- `pnpm -r typecheck`: passed.
- `cargo clippy -p goat2-host-forge -p goat2-contracts -p goat2-host --all-targets -- -D warnings`: passed before adding host tests; rerun for the final test changes.
- `cargo test -p goat2-host-forge -p goat2-contracts`: passed; the host-forge suite ran 374 tests.
- `cargo fmt --check`: passed.
- `cargo test -p goat2-host --test forge_wiring`: 65 passed, 1 failed; existing `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` timed out waiting for a WebSocket frame at line 772. The PR detail WebSocket test passed. The failing live-status test passed in isolation (1 passed); `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` then passed all 66 tests.
- Final `cargo clippy -p goat2-host-forge -p goat2-contracts -p goat2-host --all-targets -- -D warnings`: passed.
- Focused host handler and contract roundtrip tests: 1 passed each.
- `cargo test -p goat2-host-forge closing_issue_storage_is_one_pointer -- --nocapture`: detail 632 bytes, ForgeRead 632 bytes, boxed closing issues 8 bytes.
- Demo Vite emitted a ResizeObserver loop warning during the successful screenshot run.

## Open gaps
NOT RUN: none of the requested GH-15 gates.

## Host-core test fixtures
`cargo check -p goat2-host-core --tests` initially failed E0063 in four test-only detail constructors. With lead authorization, initialized the two optional fields to `None` in those fixtures, including `core/pr_watch.rs`. `cargo check -p goat2-host-core -p goat2-host --tests` then passed.
