# GitHub closing issues in pull request Summary

## Goal
Show the first ten issues a GitHub pull request will close, their states and cross-repository names, with a count of the remaining issues.

## Baseline & audit evidence
Observed baseline `dea308cda07115228b662e6b3319f64496c2c32a`. Public `PullRequestDetail` accepts additive fields; the host-private helper protocol is closed and validates them explicitly. The helper is bundled with the host.

## Decisions
A second bounded GraphQL query runs after the core detail. Errors and unsupported Enterprise schemas omit the optional field without failing the core detail. The private list is boxed to bound the size of `ForgeRead`. Unsafe issue URLs remain text, never links. Only GitHub fills the field.

## Verification proofs
- Helper fake-transport regression failed before implementation because the closing issues field was absent; it passed after implementation. It covers an issue in another repository, absent, null and unsupported responses.
- The browser regression failed before the UI change because the issue link was absent; it passed after the change. It checks issue state, cross-repository identity, safe links and the remaining count.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `pnpm check:ratchets`: passed.
- `cargo fmt --check`: passed.
- `pnpm --filter @goat2/forge-helper check:v1`: passed.
- `pnpm -r typecheck`: passed.
- `node --import ../../packages/v1/shared/src/testing/gitEnv.setup.ts --test test/contract.test.ts` in `apps/forge-helper`: 24 passed.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/ClosingIssues.browser.test.tsx` in `apps/web`: 3 passed.
- `node --import ../../packages/v1/shared/src/testing/gitEnv.setup.ts --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts` in `apps/forge-helper`: 34 passed.
- `cargo clippy -p goat2-host-forge --all-targets -- -D warnings`: passed before the last test-only addition.
- `cargo test -p goat2-host-forge`: 320 passed, 3 filesystem watcher tests timed out waiting for updates while load exceeded the core count. Each of the three passed on one isolated retry after load dropped.
- Playwright demo screenshot: passed using the temporary `gh18-temporary.spec.ts`, then removed the spec.

## Open gaps
NOT RUN: host wiring test was interrupted twice because the 1-minute machine load exceeded its core count. Final clippy after the test-only change, contract suite beyond generated tests, and size print remain unrun for the same reason.

## Review follow-up
A review of `6e5443ff614bff403e2b5f32f11e7ab2a3beb691` identified that a stalled optional query could consume the host deadline, that redirects could replay the GraphQL POST, and that malformed optional data could invalidate the core detail. The optional read now has a five-second cancellable deadline and uses the no-replay transport mode; the returned connection is checked for bounded item count, valid total and repository names, and issue titles are capped at 256 characters. Caller cancellation remains effective.

Observed: the stalled-read and bounds regressions failed before the follow-up. The helper JSONL boundary test confirms a stalled second request is interrupted and the core detail is returned; tests also cover 307/308, caller cancellation, oversized lists and titles, inconsistent counts and invalid repositories. `cargo clippy -p goat2-host-forge --all-targets -- -D warnings` passed after disk and load checks.

NOT RUN: a host fake-helper stalled-second-read test; the helper JSONL test exercises the actual optional read and cancellation boundary directly. The earlier interrupted host wiring build and full contracts suite remain unrun.
