# Release: Windows build and SignPath signing in a GitHub-hosted-only workflow run

## Goal

SignPath Foundation accepts GOAT 2's Windows signing requests: every job of the workflow run that submits them runs on
a GitHub-hosted runner. With `GOAT2_SIGNPATH_ENABLED` on, the Windows legs are built and signed in a run of the new
`.github/workflows/goat2-windows-release.yml` (no self-hosted runner anywhere in that file), which
`goat2-release.yml` dispatches for the exact release commit and tag and collects into `assemble` after verifying a
SHA-256 handoff manifest. A SignPath refusal can never look green: every run reports `signpath_signed_count=N/6`,
dry runs fail below 6/6, and published releases fail below 6/6 when `GOAT2_SIGNPATH_REQUIRED` is `on`.

Class: C4 (release and code-signing pipeline). Base `origin/goat2` `e7efde8e569`.

## Evidence

- SignPath docs, trusted-build-systems/github (fetched 2026-12-11): the connector checks "For OSS projects: All jobs of
  the GitHub workflow leading up to the signing request were executed on GitHub-hosted agents";
  `runners.require_github_hosted` "ensure[s] that all jobs of the workflow are executed on Github-hosted runners".
  The signing job needs `actions: read` and `contents: read`. Policy evaluation allows at most 3 re-runs.
- After #5108 the release run that signs still has self-hosted jobs: `Desktop macOS arm64` (mac-studio),
  `Desktop linux x64` and `Cross-build host linux-arm64` (lidge). A reusable workflow (`workflow_call`) runs inside
  the caller's run, so only a separate workflow run satisfies the policy.
- GitHub: a `workflow_dispatch` created with `GITHUB_TOKEN` always creates a new run (documented exception); the
  dispatch endpoint returns `workflow_run_id` with `"return_run_details": true` (HTTP 200) and needs
  `actions: write`; `actions/download-artifact` v4 downloads another run's artifact with `run-id` + `github-token`
  (`actions: read`). The default branch of goat-si/goat is `goat2`, so a dispatchable workflow must be on it.

## Design

### goat2-windows-release.yml (new)

- `on: workflow_dispatch` only (no push, pull_request or workflow_call). Inputs (strings): `sha`, `tag`, `version`,
  `channel`, `dry_run`, `parent_run_id`, `request_id`. `run-name: GOAT 2 Windows <tag> [<request_id>]`.
  Top-level `permissions: contents: read`. The file never contains the text `self-hosted`, `lidge` or `mac-studio`
  (comments included), and every `runs-on` is a literal GitHub-hosted label (or a matrix value that is one).
- `prepare` (`ubuntu-24.04`, `if: github.repository == 'goat-si/goat'`, `contents: read`, `actions: read`):
  validates the request before any build, all inputs through `env:`, never `${{ inputs.* }}` in `run:`:
  input formats (40-hex sha; tag `goat2-(dryrun-)?v<version>` with the dryrun prefix exactly when `dry_run` is
  `true`; version matches the channel's nightly/stable regex; `parent_run_id` digits; `request_id`
  `<parent_run_id>-<attempt>`); `GITHUB_SHA == sha` (the run's own commit is the one it builds, so SignPath's origin
  metadata names the built commit); `GITHUB_REF` is `refs/tags/<tag>` or `refs/heads/goat2`; the commit is on goat2
  (compare API, as release prepare); the parent run (`GET actions/runs/<parent_run_id>`) is a run of
  `.github/workflows/goat2-release.yml` in this repository, not completed, with `head_sha == sha` and
  `run_attempt` equal to the request's attempt. Outputs keep release prepare's names (`sha`, `short_sha`, `version`,
  `channel`, `tag`, `dry_run`) so moved steps reading `needs.prepare.outputs.*` work verbatim.
- `host_xbuild` (`ubuntu-24.04` literal, timeout 90, `contents: read`): the win-x64 and win-arm64 entries of
  release host_xbuild with the same steps (cargo-xwin pin, static CRT, clang shim, rust-cache, build, check/bundle,
  upload `<key>-host-bin`), minus the lidge slot and zigbuild steps. Runs unless `vars.GOAT2_WINDOWS_HOSTED_XBUILD`
  is `off` (then the Windows legs build natively, the path used before lidge).
- `desktop_windows` (`needs: [prepare]`, name `Desktop windows ${{ matrix.arch }}`, runs-on the matrix's
  `windows-2025` / `windows-11-arm`, timeout 180, `contents: read`, `actions: read`): the Windows steps of release
  `desktop_other` (same text), the wait-by-job-name for its cross-build (`XBUILD_WAIT_MINUTES` 90), all SignPath
  steps moved from goat2-release.yml, and the verify step with the Authenticode scopes. Then:
  1. `windows-signing.ts result`: counts the signed parts (binaries set, desktop exe only when the installer was
     rebuilt, installer) into `signed_count`, `signed_total=3`, `blocking`; summary line
     `signpath_signed_count=N/3 (<key>)`. Enforced when `GOAT2_SIGNPATH_ENABLED` is `on` and (dry run, or
     `GOAT2_SIGNPATH_REQUIRED` is `on`); `blocking` = enforced and N < 3. Always exits 0.
  2. `windows-handoff.ts write`: `<key>-handoff.json` (schema `goat2-windows-handoff-v1`: key, sha, tag, version,
     channel, dryRun, parentRunId, requestId, windowsRunId, windowsRunAttempt, signing {mode, policy, trust, binaries,
     desktopExe, installer, signedCount, total}, files and reports [{name, sha256, size}] of every regular top-level
     file of `release-platform/` and `reports/`; refuses subdirectories, links and unsafe names).
  3. Upload `<key>-assets`, `<key>-reports`, `<key>-handoff`.
  4. Fail the leg when `blocking` is `true` (after the uploads, so a refused dry run keeps its evidence).

### goat2-release.yml

- `prepare` gets a step that chooses the build legs: route `windows-run` when `vars.GOAT2_SIGNPATH_ENABLED == 'on'`,
  else `release-run`; outputs `windows_route`, `desktop_other_legs` and `host_xbuild_legs` (JSON; the Windows entries
  are dropped on `windows-run`). `desktop_other` and `host_xbuild` take `matrix.include` from those outputs.
- All SignPath steps leave `desktop_other` (signing cannot pass in this mixed run); its timeout returns to 120,
  `host_xbuild` runs only on lidge again (timeout 60, wait 60), `HOST_PREBUILT` keeps its formula.
- New `windows_signpath` (`ubuntu-24.04`, `needs: [prepare]`, `if` prepare success and route `windows-run`,
  `contents: read`, `actions: write`, timeout 330): checks out the release sha; picks the dispatch ref
  (tag push: the tag; workflow_dispatch: `goat2` only when its tip is the release sha, otherwise fails with a hint to
  push a `goat2-dryrun-v` tag); dispatches goat2-windows-release.yml with `return_run_details` and request id
  `<run_id>-<run_attempt>` (falls back to finding the run by its run-name); waits (bounded, 300 min) for the run;
  cancels the child when this job is cancelled or times out; checks the run (path, event, head_sha, head_branch,
  repository, display_title carries the request id, conclusion success); downloads each leg's assets, reports and
  handoff with `run-id`; verifies every handoff against the downloaded files (exact file set, SHA-256 and size, sha,
  tag, version, channel, dry run, parent run, request id, windows run id); writes `signpath_signed_count=N/6` to the
  job summary and job output, fails when enforced and N < 6; re-uploads `win-<arch>-assets` and
  `win-<arch>-reports` under the names assemble already downloads.
- `assemble` needs `windows_signpath` and runs when it succeeded, or was skipped on route `release-run`
  (`!cancelled()` guard so the skipped job does not skip assemble). With signing off nothing changes.

## Verification plan

- RED first: workflow-structure tests (now `scripts/release/signpath-workflows.test.ts`) (the Windows workflow has zero
  `self-hosted` references and only hosted `runs-on`, only `workflow_dispatch`, carries every SignPath step;
  release has no SignPath submit step, drops the Windows legs exactly on route `windows-run`, wires
  `windows_signpath` into assemble; moved steps stay identical to desktop_other's; actionlint 0 findings) and unit
  tests for `windows-handoff.ts` and `windows-signing.ts result`, committed before the implementation.
- Then: `node --test scripts/goat2-release.test.ts scripts/release/*.test.ts` (Node 26.12.1) and `actionlint` on every
  touched workflow, 0 failures and 0 findings.

## Build log

- RED: `93892ad5e81` added the workflow structure tests (moved to `scripts/release/signpath-workflows.test.ts` to keep `scripts/goat2-release.test.ts` under the 1000-line ratchet); on the baseline 6 of them
  failed for the expected reasons (no `goat2-windows-release.yml`; SignPath steps still in the release run; no leg
  routing step or `windows_signpath` job; actionlint on a missing file) while the 15 existing tests passed. The handoff and
  signing-result unit tests were written first too (`f7fa356d7d6`: `windows-handoff.test.ts` failed on the missing module,
  "counts unsigned parts and blocks enforced dry runs" on the missing `result` subcommand).
- `38ce49c5890`: the two workflows, generated so every step shared with `desktop_other` / `host_xbuild` is byte-identical
  (the parity test enforces it; allowed differences: the package step keeps the NSIS stage, the verify step checks
  Authenticode). The shared wait step takes its bound and native-build hint from job env.
- `551248acd3f`: `windows-handoff.ts` rewritten readable and typed, with the negative cases; `isSigningEnforced` shared by the
  per-leg result and the 6/6 count.
- `5a9f29cf466`, `54b25c894be`: review fixes (below).

## Review

gpt-6.1-terra (high), C4 security review.

- Round 1: FAIL. P1: a write-access user could dispatch the Windows run by hand against a running release of the same
  commit with another tag or `dry_run`; the parent check did not bind the parent's decision. Fixed in `5a9f29cf466`: the
  release run uploads a request record (`windows-signing-request-<run id>-<attempt>`) before it dispatches, and the
  Windows run requires every field to equal its inputs and the parent's `windows_signpath` job to be in progress. P2s
  fixed in the same commit: a failed Windows run is counted (N/6, missing legs 0/3) before the parent fails; each leg
  re-checks the waiting parent before signing.
- Round 2: PASS, no P0/P1. P2 fixed in `54b25c894be`: the re-check runs before each of the three requests. P2 documented
  as a limit in `docs/operations/windows-signpath.md`: a failed run whose handoff manifest arrived without its files stops
  the parent's verification before it writes N/6 (the job still fails, and the leg summaries keep each count).

## Verification

On `54b25c894be` (Node 26.12.1, macOS):

- `node --test scripts/goat2-release.test.ts scripts/release/*.test.ts`: 206 tests, 198 pass, 0 fail, 8 skipped (the
  same platform skips as the baseline: Windows-only, no `pwsh`, no local scratch binaries). Baseline `e7efde8e569`: 169
  tests, 161 pass, 0 fail, 8 skipped.
- `actionlint` (every workflow): no findings, exit 0; the test suite also runs it on both release workflows.
- `python3 scripts/check-workflow-pins.py`: every `uses:` ref pinned. `node scripts/check-discipline.ts e7efde8e569 HEAD`:
  0 findings.

NOT RUN: a real release run. The first dry run with signing on proves the dispatch (`return_run_details`), the cross-run
artifact downloads, the hosted cargo-xwin link on `ubuntu-24.04` and SignPath's verdict on a GitHub-hosted-only run.
NOT RUN: SignPath's view of Rust, pnpm and Go caches the Windows run restores (all are written only by GitHub-hosted jobs:
the release run's lidge legs restore and save no Rust cache, and the setup-node and setup-go caches are keyed by OS).

## Follow-up 2026-12-27: a release dispatched on its tag

Release run 52023843324 promoted `4dce056b7f4` to Stable by `workflow_dispatch` on `goat2`, which was already at
`2b747c0bf53`, and `dispatch-ref` refused it. The signing and publishing environments admit only release tags, so a Stable
promotion with `hotfix_override` has to be dispatched on `goat2-v<version>`, and `dispatch-ref` ignored that ref.

- `dispatch-ref` now returns the release tag for a `workflow_dispatch` run on exactly that tag, and only when the run's own
  commit (the runner's `GITHUB_SHA`, as in `check-request`) is the release commit. Any other tag, commit or a missing
  `GITHUB_SHA` is refused. A dispatch on another tag used to fall back to `goat2` when `goat2` was at the release commit; it
  is refused now. Dispatching on `goat2` is unchanged.
- `check-request`, `check-parent` and `check-child` already accepted a run on the release tag; a test now covers the chain.
- A run on a tag uses the scripts of the tag's commit, so this helps only releases whose commit contains it.

Review (gpt-6.1-terra, xhigh): round 1 FAIL, a P1 that the tag can move between the check and the dispatch. Withdrawn in
round 2 (PASS, no P0/P1): the tag push path has the same window, the ruleset on the release tags lets only repository
admins create or move them, and `check-request` refuses another commit. The round 1 P2 added tests for a moved tag and for a
branch named like the tag.

NOT RUN: a real release run dispatched on a tag.


