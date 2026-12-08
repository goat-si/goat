# GitHub issue writes

## Goal and baseline

GH-35d adds GitHub issue creation, comments, edits and state changes. It started from GH-35a/b at `5bc644054a32d5d4f1744c53fd6b216d15c7e69d` and was restacked after the squash `88aba0ba8f3c3401ebec193e233877fe37aa375e`. GOAT 1 `origin/dev` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` has no corresponding issue tracker write implementation under `apps/server/src` or `packages/source-control-github/src`; the REST shapes are adapted from the pinned T3 Code and Orca sources listed in `docs/PROVENANCE.md`.

## Decisions and trust boundaries

The host binds the target to the checkout's configured origin, obtains a pinned GitHub credential and fresh issue permissions, compares the expected viewer ID, validates each selected label and assignee against bounded candidates, and confirms the credential is still current before dispatch. The helper independently rereads permissions under that credential, verifies an existing target is an issue rather than a pull request, and performs at most one mutation under the no-replay transport. An unreadable or inconsistent response after mutation is unknown, not retried. Client frame inputs are closed and bounded; older remote peers must opt in to `ui_remote_panels.issue_write/1` before receiving the frame.

The create dialog is reachable from Pulls and the GH-35c issue list. Comment, edit, close and reopen are available in the GH-35c issue detail surface, including when opened from a preview. The create and edit pickers bound each result page and allow searching; selected values are revalidated on the host. A viewer who cannot be verified is refused rather than guessing permissions. The token's own GitHub scope is enforced by GitHub at the mutation endpoint.

Capability and candidate requests are reads: they use read routing and do not create permanent write receipts. Mutations reserve a durable unknown-outcome receipt before dispatch. The issue detail blocks further actions while a result is pending or unknown; after an unknown result the viewer can acknowledge checking GitHub and reload the issue.

## Verification

The helper test first failed because the write driver did not exist; the host-handler test failed first with E0599 for the missing handler; the browser test failed first because the controls did not exist. The focused helper tests, real adapter tests and browser tests subsequently passed. The host-handler test passed after the initial implementation, and the websocket create test passed with a duplicate client request dispatched once. The demo Playwright flows captured `gh35d-new-issue.png`, `gh35d-issue-list-create.png`, and `gh35d-issue-detail.png`; Vite logged its existing ResizeObserver warning and duplicate demo PR keys.

On the integration base `62d0c3e69f`, `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `cargo fmt --check`, and clippy with warnings denied for contracts and all touched host crates passed. Contract generation/bless, fixture roundtrips and the full `goat2-contracts` suite passed; `cargo check -p goat2-host-core -p goat2-host --tests` passed. `cargo test -p goat2-host-forge` passed 428 tests, `cargo test -p goat2-host --test forge_wiring` passed 72, the older-owner issue-write refusal passed, the five issue-specific host-ports receipt/routing tests passed, and the peer-envelope issue-write test passed. Focused helper tests passed 9 unit and 23 adapter/read cases; the three focused browser files passed 14 tests and the fake-host unit suite passed 33.

After rebasing onto `8a2bd3f997` (Windows CLI discovery), `cargo fmt --check` and `cargo check -p goat2-host-core -p goat2-host --tests` passed again.

NOT RUN: cross-platform host tests and full test suites of the other touched host crates.

## Review fixes

Review of `493e0e3bad` found stale-field overwrites, a duplicate-create risk after closing the dialog, and GitHub App capability reads rejected when `viewerPermission` is null. The browser regressions failed first: the labels-only edit overwrote the simulated remote title/body, and closing/reopening enabled another create after an unknown result. The helper regression failed first with `invalid issue permissions` for a null role.

Edits now compare against the snapshot captured when editing began, and send only changed fields. A repository-scoped create guard blocks other create controls while pending or unknown and persists the lock across navigation and reload; a successful explicit, complete issue-list refresh clears only an unknown attempt captured before that refresh, after a fresh host identity check. Failed, incomplete, automatic, or earlier refreshes do not clear it. An additional reload regression failed first when the guard was only in memory. App permissions preserve independently reported capabilities while role-dependent operations remain denied without a role.

On integration base `4440a1830d`, generated contracts and 44 roundtrips, host-core/host test compilation, clippy for contracts and touched host crates, 428 forge tests, all 72 forge wiring tests, workspace typecheck, ratchets, v1-lift and formatting passed. The helper suites passed 10 unit and 25 adapter/read tests; the focused browser suite passed 18 tests and fakeHost/guard unit tests passed 36. After the final refresh identity check, web typecheck, focused browser tests, fakeHost/guard tests and ratchets passed again. Demo Playwright captured `gh35d-review-refresh.png` (the demo still reports its existing ResizeObserver and duplicate-key warnings).

On base `d787aa6f7a`, the wiring suite exposed a shared-scratch collision: `pr_checkout_is_idempotent_and_confines_cwd` failed with `DirectoryNotEmpty` (OS error 66) while removing its fixed directory. The test now creates and automatically cleans its own uniquely named directory under the existing scratch parent, avoiding another lane's checkout.

After rebasing onto `98a2b38791`, contract blessing and roundtrips, host-core/host test compilation, clippy with warnings denied, workspace typecheck, ratchets, v1-lift, formatting, helper (10 unit and 25 adapter/read), fakeHost/guard (36), and focused browser (18) all passed.

The isolated `forge_wiring` rerun on `98a2b38791` passed all 72 tests, including the previously failing checkout case.

Rebasing onto `b4ad334a5e` combined GH-32's PR-template peer test with the issue-write peer test. That integration also raised `forgePort.ts` above the file-length ratchet, so the existing issue-write transport was moved into `issueWriteDispatch.ts` with a regression for unknown mutation replies and unchanged read errors. Ratchets and web typecheck passed after the move; the combined contract blessing and 44 roundtrips passed.

On `b4ad334a5e`, host-core/host test compilation and clippy for contracts and the touched host crates passed; the complete `forge_wiring` suite passed 73 tests with the scratch-isolation fix. Focused helper, browser, fake-host and guard tests passed, as did workspace typecheck before the port extraction and web typecheck afterward.

On the final integration base `18f50c43f5`, the combined contract blessing and 44 roundtrips, host-core/host test compilation, clippy for contracts and touched host crates, all 73 `forge_wiring` tests, workspace typecheck, ratchets, v1-lift and formatting passed. Focused helper tests passed 10 unit and 25 adapter/read cases; browser tests passed 18 and the fake-host/guard/dispatch unit suite passed 37.

## Targeted reconciliation after review

Review of `58f942cc03` identified that a complete first ordinary search page could still have more pages. A browser regression failed first because no targeted re-check was issued; the real-adapter regression failed first because the helper sent the ordinary state-filtered query, and the closed-frame regression failed first because the new field was not admitted.

The create guard now persists the submitted title, attempt time and viewer ID. An explicit re-check sends a first-page-only repository search for `author:@me` and a creation time two minutes before the attempt, sorted newest first, including closed issues. The host binds the search to the expected checkout origin, and the helper checks the original viewer ID with the same pinned credential before issuing the search. A matching title with a validated repository URL is shown to the user; absence is accepted only when the targeted search is complete and unpaginated. Errors, incomplete or paginated no-match results, account changes, repository mismatches and legacy locks without the needed metadata retain the guard. A demo recovery screenshot is `gh35d-recheck-found.png`.

On base `1f57e7bbd9`, the new client-frame schema and fixture, 45 contract roundtrips, host-core/host test compilation, workspace typecheck, ratchets, helper validation and adapter tests, 20 focused browser tests and 40 fakeHost/guard tests passed. The demo recovery flow passed after aligning its frozen fake-host creation clock with the UI's attempt clock. On `e81095cfb4`, those gates and clippy passed again. Its `forge_wiring` run passed the new re-check and wrong-origin cases but failed `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval`: `timed out waiting for restored main branch`; the full suite will be rerun after the next integration rebase.

On `0c8044ca30`, contract blessing and 45 roundtrips, host-core/host test compilation, clippy for contracts and touched host crates, all 437 host-forge tests and all 73 `forge_wiring` tests passed. Workspace typecheck, ratchets, v1-lift, formatting, helper tests (13 unit and 27 adapter/read), fakeHost/guard tests (40), focused browser tests (20), and the demo re-check screenshot flow also passed.

After rebasing onto `2786d14097` for TypeScript-only upstream refactors, workspace typecheck, ratchets, v1-lift, helper tests, fakeHost/guard tests and focused browser tests passed again. The Rust source and manifests were byte-identical to the checked `0c8044ca30` branch state.
