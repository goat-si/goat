# Required check contexts

## Goal
Show required base-branch status contexts, including contexts that have not reported, without treating unknown policy as passing.

## Baseline and audit
Started from integration `707317d22264d9af1d9e24f4ea40f9ad467bef37`. T3 `packages/source-control-github/src/server/pullRequestReads.graphql:24-47` at `1516df5c74da24e8d7f7ff300912db998f3d7b96` exposes per-context `isRequired` but does not enumerate missing policy contexts. GOAT 1 `packages/source-control-github/src/server/pullRequestReads.graphql:24-47` at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` likewise only annotates reported checks.

## Decisions
An optional, bounded GitHub GraphQL read combines branch protection and ref update rule contexts for the same base branch. Denied, malformed, redirected, timed-out, oversized or mismatched-base reads omit the field. A missing required context becomes a pending placeholder, and an explicitly non-required same-named check does not satisfy it. The host's extended detail envelope carries the optional field without enlarging its legacy detail variant.

## Verification
The helper regression first failed with missing `requiredContexts`, the host validator first refused the field, and the browser first could not find the unreported context. The helper fake transport now covers protection, rulesets, both, denial, redirects, malformed data, oversized data and base mismatch. Browser and host validations exercise pending presentation and the detail envelope. The demo screenshot is `gh26-required-contexts.png` in lane scratch. NOT RUN: final gates, post-rebase verification and host forge_wiring pending.

## Integration with GH-23
Rebased onto `1a31a3aaafe91f29188c1da31a32e0c3db046b17` after merge queue landed. The optional policy and queue reads share the existing total detail deadline, and a fake transport verifies both fields survive together. The checks view also treats an explicitly non-required same-named check as insufficient. `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6 tests; `cargo check -p goat2-host-core -p goat2-host --tests` passed before the last test-only edits; the required-check and PR-action browser files passed 67 tests. `python3 scripts/v1-lift.py --check` passed with 0 problems before this rebase. The first full host-forge run failed one legacy DTO test because the extended canonical fixture included `requiredContexts`; the test now removes that field before testing legacy deserialization. NOT RUN: final post-rebase gates and host forge_wiring.

## GitHub adapter request accounting
The optional policy read adds one request per detail read. The existing GitHub adapter suite initially failed two request-count assertions; they now explicitly count the policy request while continuing to assert every request uses the admitted credential. The complete adapter suite then passed all 55 tests. NOT RUN: final integration-head gate reruns.
