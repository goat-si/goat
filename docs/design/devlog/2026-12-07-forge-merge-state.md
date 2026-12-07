# Forge pull request merge state

## Goal
Expose GitHub merge-state reasons and the base-branch behind count in the pull request detail.

## Baseline & audit evidence
Baseline `3f75fd7da48bb992bd016738c014a78d9147dfa8`. Observed: the GitHub detail query already requests merge state and base comparison; the helper's closed DTO omitted both. The host rejected these new fields before the change.

## Decisions
Keep both fields optional on detail, preserve unknown state strings, reject null and invalid behind counts, and leave update-branch behavior unchanged.

## Active branch
`goat2_forge_gh04_merge_state`.

## Verification proofs
The host protocol test `merge_state_survives_detail_wire` failed before implementation because `behindBy` was an unknown field. Further results are recorded after integration.

## Open gaps
The `pr_watch.rs` test fixture needs an authorized two-field compatibility update before all-target lint can pass. The live VCS status test timed out twice and needs investigation.

## Integrated evidence
- Helper tests `test/contract.test.ts` and `test/v1/github.test.ts` with the repository Node hooks: 60 passed; new helper tests failed before the mapping and validation changes.
- Browser `MergeState.browser.test.tsx` and `PrActions.browser.test.tsx`: 63 passed; BEHIND rendering and BLOCKED action tests failed before their fixes.
- `cargo test -p goat2-host-forge`: 305 passed. The detail validation test covers future strings, nulls and count bounds.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: 6 passed and generated artifacts updated.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, `git diff --check`: passed during integration.
- Demo Playwright flow captured and visually inspected a behind PR; no T3 code was copied.
- The host wiring assertion was added after the implementation; no failing-first host-handler run is claimed.
- `cargo clippy -p goat2-contracts -p goat2-host-forge --all-targets -- -D warnings`: passed.
- `cargo clippy -p goat2-contracts -p goat2-host-forge -p goat2-host-core -p goat2-host --all-targets -- -D warnings`: failed: test fixtures in `crates/goat2-host-core/src/core/pr_watch.rs` and `crates/goat2-host/tests/remote_panels.rs` need new optional fields. The latter is updated; the former is excluded by the slice brief and requires an exception.
- `cargo test -p goat2-host --test forge_wiring`: 62 passed, 1 failed in `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` (timeout); the merge-state wiring assertion passed.
- The vendored GraphQL decoder accepts future string values, verified by a helper regression.
- NOT RUN: full all-target lint after the excluded fixture change; it awaits authorization.

- `cargo test -p goat2-contracts`: passed.
- Isolated retry of `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval`: failed with the same timeout.
- NOT RUN: full host-core test suite; final all-target lint pending the excluded fixture.
