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

NOT RUN: complete host-core and host-mesh test suites. The full host-mesh suite was started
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

On code commit `1897eb0d47`, based on integration commit `d2b4ac46cf`, the full forge suite passed
406 tests, the full contracts suite passed (including 44 round-trip tests), host wiring passed 70,
host-ports passed 107, and host-ws passed 248. Host `--tests` check, all-target clippy for the
touched crates, formatting, workspace typecheck, ratchets, both picker browser files (11 tests),
and the required fake-host unit gate (29 tests) passed. No `.dSYM` bundles were found.

The full host-core suite was interrupted after its build and initial tests because the worktree
target exceeded its 15 GiB budget (about 15.2 GiB). `kache clean --units --dry-run .` reported no
liveness receipt and kept everything; no target files or shared caches were deleted. Host-core
remains covered by the 70-test host wiring suite and all-target clippy, but its full suite is not
claimed as passed.

The lane cleanup dry run refused the GOAT-managed worktree because its basename does not match
the script's accepted lane naming pattern; no files were removed. The branch is pinned to the
tested integration commit above; newer tip `7b62a855fb` was observed afterward and must be
incorporated before opening a PR.

Review follow-up: switching templates now preserves a manually edited body. The browser regression
failed first because the second template replaced the edits, then passed. Template discovery reads
raw blob bytes, skips binary and invalid UTF-8, and rejects blobs over 8000 bytes with a visible
explanation. The two corresponding host tests failed first and passed after the change.

The GH-16 squash `d5c2eec39a` is the integration base. Peer template support is now
advertised in the mesh handshake and exposed for the target machine; older peers are denied
template-specific reads and create fields. The browser test for a capable peer failed before
the capability path and now passes; the older/unknown peer remains gated. On the current
review fix, contract generation passed six tests, both picker browser files passed 14 tests,
forge UI and port unit tests passed 37, fake-host unit tests passed 29, workspace typechecking,
ratchets, formatting, and `scripts/test-v1-lift.sh` passed. The lane target is about 16 GiB;
kache owns trimming and no build output was deleted.

Rebased onto `ac7deec638` after GH-16 landed. The new integration commit changes the forge
helper conditional cache, not the PR template code. On that rebased code, all-target clippy
passed for contracts, host-forge, host-peer, host-ports, host-ws, host-core and host;
workspace typechecking, v1-lift, both picker browser files (14 tests), and fake-host unit
checks (29 tests) passed. The host-core and host `--tests` check passed immediately before
this helper-only rebase. Additional Rust tests are waiting for the machine load to fall below 16.

On the rebased code, the full forge suite initially had 412 passes and one timeout in
`vcs_broadcaster::tests::subdir_edit_same_line_count_edit_and_new_subdir_push_live_revisions`.
That unrelated watcher test passed alone; `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`
then passed all 413 tests. The host wiring suite is running on the same code.

On the rebased code, `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` passed
all 71 tests, including selected template creation. The target-peer options handshake test
`cargo test -p goat2-host --test remote_ui_thread_start remote_options_return_peer_projects_and_enabled_providers`
passed. The focused host-ports peer-frame guard test and a repeated exact host `--tests` check
remain queued while the one-minute load is above 16.
The peer-frame guard test passed, as did `cargo check -p goat2-host-core -p goat2-host --tests`
on the rebased code. Full host-core and host-mesh suites remain NOT RUN for the reasons above.

Rebased onto integration `183d04a2d7`; the upstream involvement capability and template
capability were both preserved. The combined generated contract was regenerated and its six-test
gate passed. The complete checks recorded above were on `ac7deec638`; post-rebase checks are queued.
On integration `183d04a2d7`, workspace typecheck, ratchets, v1-lift, formatting, all-target
clippy, the host-core/host test-target check, all 419 forge tests, all 71 host wiring tests,
the peer handshake, 52 fake-host/port unit tests, and 14 picker browser tests passed. The
full host-core and host-mesh suites remain NOT RUN for the previously recorded reasons.

Rebased onto integration `8d524eb7b6` with the issue-read contract and template capability
both preserved. Generated-contract checks passed all six tests; the focused fake-host/port
unit suite passed 54 tests, and both picker browser suites passed 14. Formatting and
`git diff --check` passed. The refreshed workspace and remaining Rust gates are in progress.
The refreshed round-trip suite passed all 44 tests. Workspace typecheck, ratchets and
v1-lift also passed on `8d524eb7b6`.
`cargo check -p goat2-host-core -p goat2-host --tests` passed on the refreshed integration.
On the refreshed integration, the full forge run had 423 passes and two watcher timeouts:
`clean_repo_local_replay_emits_no_spurious_status_update` and
`tracked_files_under_common_build_dir_names_refresh_live_while_ignored_build_dirs_stay_quiet`
failed waiting for `VcsStatusUpdate` after 30 seconds. Both are outside template handling;
isolated checks and a serial rerun are pending.
Both watcher cases passed alone, then the identical four-thread full forge rerun passed all
425 tests on `8d524eb7b6`.
All-target clippy passed for contracts, host-forge, host-peer, host-ports, host-ws,
host-core and host on `8d524eb7b6`; the refreshed host wiring suite is running.
The refreshed host wiring suite passed all 71 tests on `8d524eb7b6`.
The template-specific peer-frame guard and remote-options handshake tests passed on the
refreshed integration. Full host-core and host-mesh test suites remain NOT RUN as noted above.

Rebased onto integration `4ff50f2b10`, preserving both deployment and template peer guards.
Contract generation passed six tests, round trips passed 44, fake-host/port unit tests passed
55, both picker browser suites passed 14, and formatting passed. Other gates below were run
on `8d524eb7b6` and need refreshing against this integration.
Workspace typecheck, ratchets and v1-lift passed on `4ff50f2b10`.
The refreshed host-core/host test-target check passed; the subsequent clippy start was held
by the load gate at 17.12. Earlier full clippy and Rust suites passed on `8d524eb7b6`.

Rebased onto `3e5939bfeb`. Formatting, workspace typecheck, ratchets, v1-lift, 55
fake-host/port tests and 14 picker browser tests passed; contract and Rust gates are refreshing.
Contract generation passed six tests, round trips passed 44, and the host-core/host
test-target check passed on `3e5939bfeb`.
On `3e5939bfeb`, all-target clippy passed for contracts, host-forge, host-peer, host-ports,
host-ws, host-core and host; the full forge suite passed 429 tests and host wiring passed 71.
The template-specific peer-frame guard and remote-options handshake tests passed on
`3e5939bfeb`. Full host-core and host-mesh suites remain NOT RUN as described above.

Rebased onto `8b7c015b73` preserving issue and template capabilities. Formatting, 56
fake-host/port tests, 14 picker browser tests, workspace typecheck, ratchets, v1-lift,
six contract generation tests, 44 round trips and the host-core/host test-target check
passed. Clippy was held at load 18.18; the complete prior Rust gates passed on `3e5939bfeb`.
On `8b7c015b73`, the host-core/host test-target check and all-target clippy passed. The
full forge suite passed 436 tests and host wiring passed 72; contract generation passed six
and round trips 44. Workspace typecheck, ratchets, v1-lift, formatting, 56 fake-host/port
unit tests and 14 picker browser tests also passed.
On `8b7c015b73`, all-target clippy passed for contracts, host-forge, host-peer, host-ports,
host-ws, host-core and host; the full forge suite passed 436 tests and host wiring passed 72.
The template peer-frame guard and remote-options handshake tests also passed.
