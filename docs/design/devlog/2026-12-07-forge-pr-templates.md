# PR template selection

## Goal
Offer committed PR templates from the selected base tree when creating a pull request.

## Implementation
GitHub template discovery lists bounded committed regular blobs from the resolved base tree.
An explicit `git_status.prTemplatesBase` read returns the choices only when requested; the host
advertises `git_create_pr_templates`. The create dialog passes a selected path for generated
content and seeds the editable manual body. The host validates the path against the base tree
before mutation. Explicitly clearing the body keeps it empty. The choices test has not been run
failing-first.

## Verification
`pnpm exec vitest run --project browser src/v1/seam/goat2/forge/PrTemplatePicker.browser.test.tsx`
passed five tests with a mock forge port. The first run failed because the test used the wrong
accessible label; it did not establish a failing-first product regression.
`pnpm --filter @goat2/web typecheck` passed for the picker worktree.

`cargo test -p goat2-host-forge pr_template` passed five tests; `cargo test -p goat2-host-forge
selected_pr_template` passed three tests before the additional explicit-empty-body case was added.
`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed six tests.
The focused `forgePort.test.ts` capability and transport case passed. `cargo check -p goat2-host
--tests` passed before the final test-only additions. A temporary Playwright spec passed and
captured `gh32-pr-template.png` on the Vite demo with an in-memory forge fixture.
`cargo test -p goat2-host --test forge_wiring git_status_reads_pr_templates_only_on_request`
passed one real WebSocket and Git repository test. After the command module moved, the test was
extended to create a PR with the selected path; it failed with an empty body when the path was
deliberately dropped from the command mapping and passed again after the mapping was restored.

After rebasing the stack, `cargo test -p goat2-host-forge` first timed out in an unrelated
watcher test (397 passed, one failed); that test passed alone, and the full rerun passed all 398.
The full contracts suite found that a traversal path was accepted by the client-frame decoder.
The decoder now rejects traversal, absolute and Windows-style paths; the focused public-contract
suite passed six tests. The JSON Schema carries the same path restriction and its generated
artifacts were regenerated successfully. Template path discovery now propagates incomplete or
failed Git reads instead of returning a partial list. After those fixes the focused template suite
passed nine tests and the focused public-contract suite passed six.

NOT RUN: full host-ports, host-ws and host-core test suites. The full host-mesh suite was started
but interrupted after its unrelated `pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once`
test remained stuck for more than two minutes; the focused `vcs_refs` suite passed 15 tests.
The helper test is not applicable because this slice reads local Git and does not change the forge helper.

On the rebased stack, the full forge suite passed 398 tests on rerun after one watcher timeout;
the full contracts suite passed after the traversal fix; forge wiring passed 70 tests; and
`cargo check -p goat2-host --tests` and clippy for the touched crates passed. The required
`src/host/fakeHost` unit gate passed 29 tests. The two picker browser files passed nine tests.
`pnpm -r typecheck` and `cargo fmt --check` passed.
The ratchet initially found the Git actions control over 1,000 lines; extracting dialog submission
made it pass. Existing forge UI and port unit tests then exposed an old-host quick-action regression;
after restoring the old-host behavior, both unit files passed 37 tests.

The picker also refuses to use local-host capability data for a machine-qualified remote thread
whose card has not loaded. Its browser test failed before the remote-scope guard and passed after;
the combined base and template picker browser files passed 11 tests.

On the `0dd3076ca0` integration base, the complete host WebSocket suite passed 70 tests, the
required fake-host unit gate passed 29 tests, both picker browser files passed, typechecking and
ratchets passed, and clippy passed across the touched Rust crates.
