# Release: Windows cross-builds on GitHub-hosted runners while SignPath signs

## Goal

SignPath Foundation accepts the Windows signing requests of `goat2-release.yml`: no job that produces the Windows
host binaries runs on a self-hosted runner while `GOAT2_SIGNPATH_ENABLED` is `on`.

## Baseline & Audit Evidence

Baseline `origin/goat2` `5436de3bf6a`.

- Observed (job log of release run 48600638482, "Desktop windows x64", 2026-12-10): all three SignPath requests of
  the leg failed with "At least one job that had an impact on the artifact creation was executed on a
  non-github-hosted runner but only GitHub hosted runners are allowed"; the leg shipped unsigned. The win-arm64 leg
  failed the same way (six requests in total, as reported by the coordinator).
- Observed (jobs API of that run): "Cross-build host win-x64" and "Cross-build host win-arm64" ran on
  `self-hosted,linux,x64,lidge`; the Windows legs downloaded their `host-bin.tar`. Also self-hosted in the same run:
  "Desktop linux x64" and "Cross-build host linux-arm64" (lidge) and "Desktop macOS arm64" (mac-studio); all had
  started before the first signing request at 17:23:25Z.
- SignPath docs (trusted-build-systems/github): the connector checks that "all jobs of the GitHub workflow leading up
  to the signing request were executed on GitHub-hosted agents"; `runners.require_github_hosted` "ensure[s] that all
  jobs of the workflow are executed on Github-hosted runners". The changelog exempts skipped jobs and jobs that run
  no steps.
- "Rebuild the Windows installer around the signed desktop exe" was skipped because `windows-signing.ts apply` wrote
  `signed=false` after the refused request (`scripts/release/windows-signing.ts` `applySignedFiles`); it runs once the
  exe request succeeds and the returned file verifies.

## Decision

- `host_xbuild` keeps its job condition (`LIDGE_RUNNERS == 'on'`); its Windows legs run on hosted `ubuntu-24.04`
  when `GOAT2_SIGNPATH_ENABLED == 'on'`, otherwise on lidge. `linux-arm64` stays on lidge. Because the condition is
  unchanged, `desktop_other`'s `HOST_PREBUILT` still names exactly the legs that are cross-built, so no leg waits for
  a skipped job. With lidge off, the Windows legs build natively on `windows-2025`/`windows-11-arm` as before.
- The lidge slot step (workspace wipe, `TMPDIR`, now also `CARGO_BUILD_JOBS=8`) runs only on self-hosted runners;
  hosted legs restore a Rust cache saved by a goat2 release run, as `desktop_other` does.
- A hosted cross-build of the Windows legs while lidge is off would need a dynamic matrix (a job-level `if` cannot
  drop single matrix legs); left out.

## Verification

- Red first: `scripts/goat2-release.test.ts` "with SignPath on, every job behind a Windows artifact runs on a
  GitHub-hosted runner" evaluates the workflow's own `if`, `runs-on` and `HOST_PREBUILT` expressions for every
  `LIDGE_RUNNERS` x `GOAT2_SIGNPATH_ENABLED` value and matrix leg; it failed on the baseline (win-x64 cross-build on
  lidge with signing on) and passes with the fix.

## P2 follow-up (review round 1)

- A hosted Windows cross-build usually starts cold (its cache is saved only by a goat2-branch release run), so with
  SignPath on its timeout and desktop_other's `XBUILD_WAIT_MINUTES` are 90 minutes (lidge legs keep 60). The test
  checks that every leg waits at least as long as its cross-build may run.

## Review and owner decision

- gpt-6.1-terra round 1: FAIL with P1 (SignPath's "all jobs of the workflow" wording vs the remaining lidge and
  mac-studio jobs of the same run; a documented policy conflict, not a proven refusal) and P2 (cold hosted cache vs the
  60-minute bound, fixed above).
- Coordinator decision 2026-12-11: land this minimal fix and run one dry run as the empirical probe; if SignPath still
  refuses because of the lidge or mac-studio jobs, follow up with a GitHub-hosted-only Windows workflow run.

## Open

- SignPath words the rule as "all jobs of the workflow". If the next signed run is still refused with the same
  message, the remaining self-hosted jobs of the run count too, and the Windows legs need a GitHub-hosted-only
  workflow run of their own.

NOT RUN: a release run with the hosted Windows cross-builds (tag or workflow_dispatch); the first one proves the
hosted cargo-xwin link (LLVM 18 on ubuntu-24.04) and the SignPath verdict.
