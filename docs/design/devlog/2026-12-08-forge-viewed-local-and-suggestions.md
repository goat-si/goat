# Forge local viewed files and suggestion lines

## Goal and baseline

GH-08 adds local viewed marks and range selection for providers without a host viewed API. Baseline `350c90e2fd249f66b91e80411d05fa74cdc5e0d2`; GOAT 1 reference `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

## Decisions

Local marks are scoped by machine, forge host, repository, pull request and head SHA, and bounded to 100 scopes and 2,000 paths per scope. GitHub's host-backed writes remain unchanged. Commit-specific diffs do not set head marks. GH-11b needs original line range and diff hunk data on review comments; the current public comment contract has neither.

## Verification

Observed: the focused browser regression failed first at the absent viewed checkbox after the diff loaded; it passed after the implementation (one test). `python3 scripts/v1-lift.py --check` passed with zero problems after updating the adaptation hash. `pnpm check:ratchets` passed.

NOT RUN: final focused and existing Code browser suites after subsequent edits; final workspace typecheck; demo screenshot; GH-11b implementation and all its gates.
