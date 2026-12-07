# PR creation base selection

## Goal
Let users choose a remote base branch when creating a pull request.

## Baseline and decisions
The existing create action already accepts `prBaseBranch`; its default uses the primary remote.
The picker reads bounded remote refs on demand and only offers the field when the host advertises
support. Remote-thread selection remains unavailable until the target host's capability can be
verified. Forks whose PR target differs from the primary remote need a follow-up: the current
create driver does not specify a separate base repository.

## Active branch
`goat2_forge_gh16_create_base`, based on `origin/goat2`; host validation commit `9f818aa99d`.

## Verification
On the pre-rebase host change, `cargo test -p goat2-host-forge create_pr_` passed six tests;
the missing-base case failed before its fix. `cargo check -p goat2-host --tests` passed before
the subsequent picker and capability changes.

On the picker worktree, `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`
passed six tests, `pnpm -r typecheck` passed, and the focused `PrBasePicker.browser.test.tsx`
passed one Chromium test. `pnpm check:ratchets` passed. The browser test was not run before
implementation.

NOT RUN: full create-flow browser test, screenshot, clippy, host mesh tests, and full touched-crate tests.

## Open gaps
Complete the browser and host checks and screenshot; implement GH-32 on the stacked branch.
