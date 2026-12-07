# GitHub pull request base branch

## Goal
Let a repository writer choose a new base for an open GitHub pull request, with a warning that the diff and checks will change.

## Baseline & audit evidence
- Stacked on GH-15 at `7aadcb7c36` (integration baseline `999b1986ac63c8ab3b6ae7eeade42b67607bc2db`).
- GOAT 1 `apps/web/src/components/pullRequest/PullRequestBaseBranch.tsx:85` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` displays the base and behind status; it has no base-change control. The picker and confirmation are new.
- The existing `pr.update` write is credential-bound, single-attempt and invalidates detail after dispatch; the host checks fresh permissions and PR state before the new base write.

## Decisions
Read at most 100 branch names from the base repository, show an explicit error when unavailable and indicate a possibly incomplete list at 100. Search the bounded list locally. GitHub PATCH uses the admitted credential once; a malformed successful response is an unknown outcome. Restrict updates to open GitHub PRs and repository writers.

## Verification proofs
- Failing first: fake transport could not PATCH and detail omitted candidates; host input rejected baseRefName; browser had no change-base control.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed.
- `node --import ./test/support/v1Hooks.ts --test test/v1/github.test.ts` from `apps/forge-helper`: 44 passed, including no-retry and malformed-response handling.
- `pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrActions.browser.test.tsx` from `apps/web`: 47 passed, including writer gating, confirmation, error and unknown outcome.
- `pnpm -r typecheck` and `pnpm check:ratchets`: passed.
- Demo Playwright test opened the confirmation, captured the screenshot, confirmed the write and observed the changed branch. Vite emitted a ResizeObserver loop warning.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge -p goat2-contracts`: passed; the host-forge suite ran 375 tests.
- `cargo fmt --check`: passed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring`: 66 passed.
- `cargo clippy -p goat2-host-forge -p goat2-contracts -p goat2-host-core -p goat2-host --all-targets -- -D warnings`: passed, including host-core test targets.

## Open gaps
NOT RUN: none of the requested GH-14 gates. The optional GitHub branch read shares the detail deadline and can add up to five seconds before the existing closing-issues read.

## Review follow-up, 2026-12-08
The picker now requests `pr.base_candidates` only when opened. A fake GitHub transport confirms a stalled branches endpoint is never contacted by the detail read. Before a base write, the host fetches candidates again under the admitted credential, validates the result, and refuses missing or unavailable candidates. The list remains bounded to 100. The earlier note about an extra detail-read delay describes the superseded implementation.

- Initial helper tests failed first: the old detail read contacted a stalled branches endpoint and the candidate RPC was missing. Both pass with the new read path; the detail test also verifies closing issues are still requested.
- Host dispatch test exercises an allowed candidate, a changed/missing candidate and an unavailable candidate read; the focused test passes.
- The PR actions browser suite passed 56 tests; the helper GitHub suite passed 51 and helper RPC suite passed 15. The demo on-demand picker and confirmed update passed.
- Combined Rust check on the merged GH-15 base failed before tests in `crates/goat2-host-core/src/mcp/remote_dispatch.rs:12488`: `preparation_failure_summary` is called with two arguments but requires three. The same code is present at `6519264bfd`; integration fixed it in `d6c22f0b14` after that base.

NOT RUN: final gates on the rebased head; they follow the rebase.

Post-rebase proof on the GH-15 head `6519264bfd`: `pnpm -r typecheck`, `cargo fmt --check`, the GitHub helper tests (51), helper RPC tests (15), PR actions browser tests (56), and `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge -p goat2-contracts` (380 host-forge tests) passed. `cargo clippy -p goat2-host-forge -p goat2-contracts --all-targets -- -D warnings` passed. `cargo test -p goat2-host-ports base_candidates_are_taken_as_a_scoped_read` passed. The demo picker, fresh candidate request and confirmed update passed before rebase on the same source tree.

The full host wiring test could not compile because the GH-15 base has the two-argument `preparation_failure_summary` call at `crates/goat2-host-core/src/mcp/remote_dispatch.rs:12488`; integration fixed it in `d6c22f0b14`. The combined clippy gate stopped on the unchanged `crates/goat2-host-memory/src/memory/dream.rs:5618` while-let lint. `pnpm check:ratchets` reported 251 Rust files over 1000 lines against a 250 ceiling; the GH-15 base also contains 251. These base failures were fixed on integration in `9aa117b975`. NOT RUN: live-host wiring tests on a base containing those fixes.

## Integration rebase, 2026-12-08
Rebased the three GH-14 commits onto integration `3672f22d7dcf7714e491663bf65019d46fc4c93c` after GH-15 landed. Preserved workflow cancellation and comment deletion across conflicts, and removed duplicate fields from two host test fixtures.

Observed: contract bless `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6; helper RPC tests passed 16 and GitHub helper tests passed 51; PR actions and discussion browser files passed 67; `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, `cargo clippy -p goat2-host-forge -p goat2-contracts --all-targets -- -D warnings`, and `cargo check -p goat2-host --tests` passed. `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` passed 67. The initial clippy run found duplicate fields in the rebased fixtures; those were removed and clippy passed. The demo base-change flow passed and Vite reported a ResizeObserver loop warning.

`RUST_TEST_THREADS=4 cargo test -p goat2-host-forge -p goat2-contracts` passed (385 forge tests). NOT RUN: none of the requested checks on this integration base.

A later integration advance included GH-10 at `80fddd10c9`; rebased GH-14 onto `5ec3cd587f095f72e6c6ffe96d320d156acc0a4a` and retained dismiss-review fields and demo actions. Helper RPC tests (17), GitHub fake-transport tests (51), and the PR-actions/discussion browser suites (68) passed on this base. NOT RUN: post-rebase contract bless, workspace typecheck, ratchets, Rust clippy, host check and wiring; the machine load is above the configured 16 limit.
