# Report repository test and comment totals

## Goal and audit

On `goat2` at `f4bd9ea6d89c54b419e068854b5301c0cda58c1c`, the trusted launcher
(`scripts/run-policy.sh:28-31,68-74,85-88`) checks both recorded ceilings and actual base counts.
The candidate checker repeats these checks in `scripts/check-ratchets.ts:157-173`.
GOAT 1 at `916b5ccc1b2:oxlint-plugin-goat/codeBudget.ts:7-17` defines per-file budgets.

## Decision

On `chore/relax-volume-ratchets-to-report-only`, the approved exceptions are
`test-files-total`, `test-lines-total` and `comment-lines-total`. Keep their JSON records
and numeric validation. Only hard ceilings can be lowered automatically. Pin oversized
test files to the measured base even when its JSON ceiling has spare capacity.
Keep all per-PR test and comment checks.

## Local proof

- Observed before the fix, the updated ratchet suite rejected the first volume increase
  and pinned all four measurements. Both cases passed after the fix.
- In the candidate working tree, `node scripts/check-ratchets.ts --lower` with the
  three records temporarily at zero exited successfully and preserved the zeros.
  Restored the original values. The scanner found 7,804 test files, 2,738,933 test
  lines (one fewer), 311 oversized tests and 374,078 comment lines.
- NOT RUN: Hosted CI. Delivery is a local bundle with exact-head verification in the PR body.
