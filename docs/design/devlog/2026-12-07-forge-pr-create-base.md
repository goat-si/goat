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
`goat2_forge_gh16_create_base`, based on `origin/goat2`; host validation commit `9022b81ede`.

## Verification
On the pre-rebase host change, `cargo test -p goat2-host-forge create_pr_` passed six tests;
the missing-base case failed before its fix. `cargo check -p goat2-host --tests` passed before
the subsequent picker and capability changes.

On the picker worktree, `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`
passed six tests, `pnpm -r typecheck` passed, and the focused `PrBasePicker.browser.test.tsx`
passed three Chromium tests, including the create flow and old-host gate. `pnpm check:ratchets`
passed. The browser tests were not run before
implementation.

`cargo test -p goat2-host-mesh vcs_refs` could not compile the integration base: in
`crates/goat2-host-peer/src/peer.rs:175` the `MESH_CAPABILITIES` array has 54 entries on Unix
but its declared length is 53 (`E0308`). After a temporary count fix in `59a6151af8`, the same
command passed all 15 selected tests, and `cargo check -p goat2-host --tests` passed. The temporary
fix was dropped on rebase because the newer integration base already has the corrected count.

Review follow-up: the primary base remote now selects the explicit `gh pr create --repo` target
and bounds the existing-PR lookup to that repository. Generated context uses the same base remote.
The picker searches substrings without prefixing the remote, while keeping reads bounded to five
pages and filtering results to the primary remote.

Before the follow-up, `cargo test -p goat2-host --test forge_wiring
gh_create_uses_primary_base_repository_in_fork_layout` failed because the fake `gh` rejected a
missing `--repo`; after the change it passed. `cargo test -p goat2-host-forge
pr_context_uses_selected_base_remote_not_fork_upstream` failed before the change because the
prompt included the fork-only base commit, and passed afterward. The nested-branch browser test
failed before the substring fix and the complete picker browser file passed four tests afterward.

The follow-up also resolves Git's rewritten fetch URL for the base and the actual push URL for the
head. It retains the push destination, qualifies a fork head for `gh pr create`, and filters
existing PRs by head repository. Ambiguous push URLs and incompatible head repositories fail
closed. The fake-`gh` fork test failed before Git URL rewriting was honored and passed after the
change, including a distinct push URL and two forks with the same branch name.

The existing old-host quick-action unit test failed when the dialog was made unconditional. The
action now opens the dialog only when the picker is available or manual text is needed; the full
forge UI unit file then passed 15 tests, and the base-picker browser file passed four.

The picker capability is now disabled for a remote thread even before its card loads. A browser
test using a machine-qualified thread key failed before this guard and passed afterward; the full
base-picker browser file passed five tests.

The temporary Playwright spec passed and captured `gh16-base-picker.png` using the Vite demo
host. Its create dialog was mounted with an in-memory forge fixture after opening a demo PR;
it is a UI rendering proof, not a live Git integration test.

NOT RUN: clippy and full touched-crate tests.

## Open gaps
Complete the browser and host checks and screenshot; implement GH-32 on the stacked branch.
