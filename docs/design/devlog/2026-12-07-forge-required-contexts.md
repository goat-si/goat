# Required check contexts

## Goal
Show required base-branch status contexts, including contexts that have not reported, without treating unknown policy as passing.

## Baseline and audit
Started from integration `707317d22264d9af1d9e24f4ea40f9ad467bef37`. T3 `packages/source-control-github/src/server/pullRequestReads.graphql:24-47` at `1516df5c74da24e8d7f7ff300912db998f3d7b96` exposes per-context `isRequired` but does not enumerate missing policy contexts. GOAT 1 `packages/source-control-github/src/server/pullRequestReads.graphql:24-47` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` likewise only annotates reported checks.

## Decisions
An optional, bounded GitHub GraphQL read combines branch protection and ref update rule contexts for the same base branch. Denied, malformed, redirected, timed-out, oversized or mismatched-base reads omit the field. A missing required context becomes a pending placeholder, and an explicitly non-required same-named check does not satisfy it. The host's extended detail envelope carries the optional field without enlarging its legacy detail variant.

## Verification
The helper regression first failed with missing `requiredContexts`, the host validator first refused the field, and the browser first could not find the unreported context. The helper fake transport now covers protection, rulesets, both, denial, redirects, malformed data, oversized data and base mismatch. Browser and host validations exercise pending presentation and the detail envelope. The demo screenshot is `gh26-required-contexts.png` in lane scratch. Initial results are superseded by the integration runs below.

## Integration with GH-23
Rebased onto `1a31a3aaafe91f29188c1da31a32e0c3db046b17` after merge queue landed. The optional policy and queue reads share the existing total detail deadline, and a fake transport verifies both fields survive together. The checks view also treats an explicitly non-required same-named check as insufficient. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests; `cargo check -p goat2-host-core -p goat2-host --tests` passed before the last test-only edits; the required-check and PR-action browser files passed 67 tests. `python3 scripts/v1-lift.py --check` passed with 0 problems before this rebase. The first full host-forge run failed one legacy DTO test because the extended canonical fixture included `requiredContexts`; the test now removes that field before testing legacy deserialization. The repaired-base runs are recorded below.

## GitHub adapter request accounting
The optional policy read adds one request per detail read. The existing GitHub adapter suite initially failed two request-count assertions; they now explicitly count the policy request while continuing to assert every request uses the admitted credential. The complete adapter suite then passed all 55 tests. NOT RUN: final integration-head gate reruns.

## Integration gate on 2026-12-08
On base `9670363a95833968952bdd32eeac5ebe9db8d703`, the required contract generation passed 6 tests; the fake-host unit suite passed 29; v1-lift reported 0 problems; the policy helper tests passed 3 including a cancelled stalled read. `cargo check -p goat2-host-core -p goat2-host --tests` failed in unchanged `crates/goat2-host-peer/src/peer.rs:196`: `MESH_CAPABILITIES` declares 57 entries but has 59. The integration lane was asked to repair the base. The repaired-base runs are recorded below.

The full forge suite on `9670363a95833968952bdd32eeac5ebe9db8d703` completed with 394 passes and three VCS watcher timeouts; each of those three tests subsequently passed individually. Integration fixed the separate peer capability-count failure in `d2b4ac46cf`; validation on that repaired base is pending. The repaired-base runs are recorded below.

## Repaired-base verification
On integration `d2b4ac46cf09ffc1b1f16043d2c7c90a7d4565da`, `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests; `RUST_TEST_THREADS=4 cargo test -p goat2-contracts` passed, including 44 roundtrip tests; `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge` passed 397 tests; `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring` passed 68 tests. `cargo check -p goat2-host-core -p goat2-host --tests`, `cargo clippy -p goat2-contracts -p goat2-host-forge --all-targets -- -D warnings`, `cargo fmt --check`, `pnpm -r typecheck`, `pnpm check:ratchets`, and `python3 scripts/v1-lift.py --check` passed. The policy helper test passed 3 tests, the two browser files passed 67 tests, and `pnpm exec vitest run --project unit src/host/fakeHost` in `apps/web` passed 29 tests. The last full forge run supersedes the recorded three transient watcher timeouts. NOT RUN: workspace-wide test suite; it was outside this slice's gates.

## Final verification
Rebased on `9fdcdf064ef9d2aa48286c346c6537b8f1aaf599`; the only change from `d2b4ac46cf09ffc1b1f16043d2c7c90a7d4565da` is an unrelated web seam test. On the latter identical Rust inputs: generated contracts passed 6 tests; the full contracts suite passed including 44 roundtrip tests; host-forge passed 397 tests with `RUST_TEST_THREADS=4`; host forge_wiring passed 68 tests; `cargo check -p goat2-host-core -p goat2-host --tests` and touched-crate clippy passed. On the final base, `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo fmt --check`, `python3 scripts/v1-lift.py --check`, the fake-host unit suite (29 tests), browser suites (67 tests), and policy fake-transport tests (3 tests) passed. The demo screenshot `gh26-required-contexts.png` was refreshed; Playwright passed while Vite logged a ResizeObserver loop warning. No `.dSYM` bundles were present in the worktree target. NOT RUN: workspace-wide test suite, outside the requested slice gates.
