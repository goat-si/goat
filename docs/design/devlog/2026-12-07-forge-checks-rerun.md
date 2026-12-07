# 2026-12-07 forge: re-run failed checks (lane F, slice 2)

Branch goat2_forge_checks_rerun, base origin/goat2 3f4a5f0ed4f. Benchmark and order: [forge-benchmark.md](../forge-benchmark.md).

## Conclusion

The PR panel offers "Re-run failed checks" when a check failed and the viewer can write to the repository (the
same grant as approving workflow runs). Two clicks; the request names the head shown, and the helper refuses
when the head moved. The helper reads the head's workflow runs (three pages of 100 at most), takes completed runs
that ended in failure, timed_out, cancelled or startup_failure, and asks GitHub to re-run their failed jobs one at
a time. Some accepted and some refused is reported as an unknown result; all refused is forbidden or transport.
The code is GOAT 2's own (apps/forge-helper/src/drivers/github-rerun.ts) over the vendored GitHubRest client, so
the pinned v1 provider stays verbatim. T3 Code GitHubPullRequestApi.ts:3101; Orca rerun-pr-checks.ts:79-103.

## Evidence

- apps/forge-helper test/github-rerun.test.ts: 5 tests (selection by head and conclusion, paging bound, nothing to
  re-run, refused and partial results, malformed replies and unsafe names post nothing). Helper suite: 104 + 112 passed.
- PrActions.browser.test.tsx: 3 new tests (two-click re-run with the head shown; hidden when all checks pass;
  hidden without the permission); the first fails without the panel change. Suite 40 passed.
- pnpm -r typecheck clean; GOAT2_CONTRACTS_BLESS regenerated PullRequestAction; cargo test -p goat2-contracts clean;
  web unit i18n + forge tests 205 passed.
- check:v1 reports 4 drift errors that exist on origin/goat2 3f4a5f0ed4f too (not from this change).

NOT RUN: a live re-run against GitHub (a write on a real repository); Windows/Linux UI.

## What did not improve / open

- Agents still cannot re-run CI through GOAT 2's MCP (no pull_request.action surface).
- The job log excerpt is the next slice.
