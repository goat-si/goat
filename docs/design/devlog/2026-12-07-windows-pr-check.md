# Windows PR compile check

## Goal
Catch Windows product compilation regressions on sensitive same-repository PRs.

## Baseline and decisions
- Reported: CI run 47762202434 at `a0ffbbccc4bd130356edf2e4c06cba665d1af853` found Unix-specific parity code and Windows test compilation failures.
- The coordinator directed the gate to check library and binary targets, excluding the Unix-only `goat2-parity` development tool. Windows test targets remain outside this gate.
- The job preserves the fork isolation boundary and reports multiple failures with `--keep-going`.

## Verification and open gaps
- Observed: `actionlint .github/workflows/ci.yml` and `git diff --check` passed on `a1e9d454961a7a54b242aa47517a83458aee1f0d`.
- NOT RUN: Windows compilation and intentional regression probe on the updated head; the coordinator watches CI.
