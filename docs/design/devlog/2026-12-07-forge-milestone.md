# GitHub pull request milestone

## Goal
Show, set and clear a PR milestone from Summary, retaining explicit clear semantics.

## Baseline & Audit Evidence
Based on assignee branch commit `d70726ed6f`, itself based on `735bd9ef7a50c75b92224d0a968b5ee4078f91ea`. GOAT 1's GitHub provider has no milestone implementation; reviewer and label operations are the local precedent.

## Decisions
Read at most 50 open milestones and preserve the current one separately. A required nullable write value distinguishes clear from omitted input. Use pinned credentials, confirm the API result and never replay writes.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `goat2_forge_gh13_milestone` | Milestone | In progress |

## Verification Proofs
Observed: `CARGO_BUILD_JOBS=6 cargo test -p goat2-host-forge milestone_operations_require_explicit_set_or_clear_and_permission` failed before implementation on the unknown candidate operation (1 failed).
Observed: `cargo test -p goat2-contracts` passed. Clippy passed with `--all-targets -- -D warnings` for `goat2-host-forge`, `goat2-contracts`, `goat2-host-ports`, `goat2-host-core`, `goat2-host-peer`, `goat2-host-ws`, and `goat2-host`. In `apps/forge-helper`, the three GitHub test files passed 64 tests, and `node --test test/pr-writes.test.ts test/provider-writes.test.ts` passed 17 tests after the response identity fix.
Observed: a temporary Playwright demo screenshot spec passed. The console also reported a duplicate pull-request row key; the warning should be investigated separately. Before the successful screenshot, a test using the button role failed because the picker trigger is a combobox.
Observed: under concurrent Rust checks, the first complete forge-host rerun timed out in `clean_repo_local_replay_emits_no_spurious_status_update` (325 passed, 1 failed); the first host wiring run timed out in `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` (63 passed, 1 failed). Both passed on subsequent runs without concurrent builds.
Observed: `CARGO_BUILD_JOBS=6 cargo test -p goat2-host-forge` passed all 326 tests on the subsequent run.
Observed: `CARGO_BUILD_JOBS=6 cargo test -p goat2-host --test forge_wiring` passed all 64 tests on its subsequent run.

Observed: `cargo fmt --check`, `pnpm -r typecheck`, `pnpm check:ratchets`, and the people-control browser suite passed (23 tests); the action-port unit suite passed (25 tests).

NOT RUN: A host-level optional-query timeout integration test; the helper transport tests exercise bounded cancellation.

## Open Gaps
The demo emits a duplicate PR-row key warning. The milestone-specific WebSocket test was added after implementation and has no recorded failing-first run.

## Contracts and host routing proof
- Baseline `d70726ed6f08b7bfbd81e85fe1aec7d88ec50ea5`. Added required-nullable milestone contracts, closed frames, fixtures and generated TypeScript/schema inventory; routed candidate reads and durable writes through local, peer, phone and receipt paths.
- `cargo test -p goat2-contracts --test pr_write_frames milestone_frames_and_results_enforce_nullable_contract`: failed before implementation on unknown candidate frame; passed after.
- `cargo test -p goat2-host-ports milestone_read_and_write_route_to_forge`: failed before dispatch implementation because the candidate frame was not routed; passed after.
- `cargo test -p goat2-contracts --test pr_write_frames --test pr_write_contract --test roundtrip`: passed (5, 7 and 43 tests).
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: passed (6 tests), regenerated TypeScript, schemas and fixture module.
- `git diff --check`: passed.
- NOT RUN: Separate phone and peer test suites; their code was checked by multi-crate Clippy and the host wiring suite.

## Upstream integration

Merged the updated assignees branch at `30d782e514ab6859c1ddebdc6b5cb026113cb418`, including upstream integration through `619cc976fd73f9d8a2751a81421e89ab5c8e0e60`. Preserved the per-domain locale catalogs and kept the assignee and milestone frames at the end of `ClientFrame`.

Post-merge checks are recorded below.

Observed after the assignee-branch merge: contract generation, PR frame/contract and round-trip tests passed; workspace typecheck, 23 people-control browser tests, 74 focused helper tests, 18 helper write tests, two-crate Clippy, `pnpm check:ratchets` and `python3 scripts/v1-lift.py --check` passed. The picker clear behavior is recorded as an adaptation, and milestone integration tests were split from the GitHub test file to keep the existing size ceiling.

After merging the updated assignee branch, generated/round-trip/PR-frame/PR-write contract tests passed; two-crate Clippy, workspace typecheck, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, 74 helper tests, 18 write tests, 23 browser tests, and the focused milestone WebSocket handler test passed. A final formatting-only update from the assignee branch was merged afterward. The candidate picker adaptation is recorded in `scripts/v1-lift.d/pr_panel.txt` and `docs/PROVENANCE.md`.

## Rebase for PR

Reapplied the milestone slice onto the rebased assignee commit `c54da3789a3186d974ded848bc5a2bbaf2a0120b` (itself based on `69b758f1c23f52710b575054d3fd01e4dbb3bbd5`). Post-rebase checks are in progress.

## Rebase on updated assignees

Rebased the milestone slice onto `b07e124e87b8878cf45a1b625c8c6c306b680133`, preserving rerun-all and PR list filters. Observed on tree `5f2c9ffb9bf6ce870064b064b8664a16f59dedc0`: contract blessing and generated/round-trip tests (6/43), `cargo check -p goat2-host --tests`, two-crate Clippy with warnings denied, helper tests (81 and 22), browser tests (23), sequential workspace typecheck, ratchets, formatting and v1-lift all passed. The only later tree change was this verification note.

## 2026-12-08 bounded search

Added a validated query for milestone candidates. Searches scan at most ten pages of 50 open milestones and report incomplete results; writes validate a selected number through a fresh repository-scoped milestone read. The picker debounces remote search and explains bounded results.

Observed before implementation: the later-page helper test, host query-validation test and browser search test each failed. After implementation, the milestone helper tests passed (16), generated/frame contract tests passed (6/5), the people-panel browser suite passed (24), the full forge-host suite passed (394), the milestone WebSocket handler test passed, workspace typecheck, i18n and ratchets passed. An earlier forge-host run failed three helper-spawn tests when wrapped at nice 10 and two watcher deadlines; a second run at nice 5 passed 393/394 with one watcher timeout, and the third run passed all 394. The fake-host unit gate had the known hard-coded actions-list failure (28 passed, 1 failed); the coordinator assigned that assertion to FCI-1208.

NOT RUN: Final rebase gates on the later upstream base; they follow after GH-14 integration.

## Rebase including merge queue

Rebased the milestone commits onto `1a31a3aaafe91f29188c1da31a32e0c3db046b17`, preserving merge-queue capabilities and permission gates. On commit `2abfd2998131aac719cebe8d0d92979e9a7c203a`, workspace typecheck, ratchets, v1-lift, formatting, host test compilation, two-crate Clippy, all 398 forge-host tests, all 69 forge wiring tests, 90 focused helper tests, 24 browser tests and the full contracts suite passed. Contract blessing and roundtrip also passed on the same source with only subsequent test and documentation changes. Updated the fake-host exact actions assertion to include upstream merge-queue actions.
