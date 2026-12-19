# Native PR evidence gate

## Goal
The PR Evidence check fails a native iOS or Android pull request that changes production files under
`apps/mobile-ios/` or `apps/mobile-android/` until its description links a `scripts/pr-evidence-upload.sh` upload
for the current head, on every base branch. Pull requests opened before the rule are grandfathered by number.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 65516bca12 (observed). `.github/scripts/pr-evidence.cjs` matched only `apps/mobile/` among the
  mobile roots, and `.github/workflows/pr-evidence.yml` ran only for `base.ref == 'goat2'`, while most native pull
  requests stack on wave or trunk branches (observed with `gh pr list`, 2026-12-19).
- GitHub changelog 2025-11-07 (effective 2025-12-08): `pull_request_target` always reads the workflow file and the default
  checkout from the default branch (reported by GitHub). The default branch is `goat2` (observed).
- `pr-labeler.yml` already runs `pull_request_target` on stacked native pull requests, and its run for #6513 carried
  the pull request head SHA, so its check lands on the pull request (observed).
- `goat2` has no branch protection and no ruleset requiring `UI screenshot` (observed by the reviewer).

## Decisions
- Trigger `pull_request_target`. Stale stacked bases cannot keep old rules, because GitHub reads the file and the
  checked-out rules from `goat2`. The job checks out only `.github/scripts` from the default branch, with
  `persist-credentials: false`, workflow `permissions: {}` and job-level read access. It has no `run:` step, and pull request
  text is read through the API inside `actions/github-script`.
- Concurrency group `pr-evidence-target-<number>`. A stacked base that still has the old `pull_request` copy runs in
  `pr-evidence-<number>`, and a shared group would let that run cancel the new one.
- `assess` takes the base ref and the number. Web, desktop and RN mobile rules apply on `goat2` only, as before.
  The native rule applies on any base from `NATIVE_EVIDENCE_FROM_PR` up. `assess` throws when the cutoff, the base ref or
  the number is missing.
- Native production means every file under the two roots except `apps/mobile-ios/Tests/**`, Android test source sets
  (a module's `src/test/` or `src/androidTest/`, or the same name plus a capitalised variant
  such as `src/testPreviewDebug/`), Markdown and `.gitignore`. The Gradle wrapper counts because it selects the Gradle that builds
  the APK. `.gitignore` is exempt because it only changes what git tracks.
- The rule tests moved to `triage-rules.yml`, which runs them on the pull request's own files.

## Delivery
- Pull request #6523 against `goat2`. `NATIVE_EVIDENCE_FROM_PR = 6523`, so the native backlog through #6513 and the
  trunk pull requests #6517 (iOS) and #6522 (Android) stay below the cutoff.

## Verification
Recorded in the pull request description with exact commands and counts.
NOT RUN: a live `pull_request_target` run, which only happens after the file is on `goat2`.

## Review
- Round 1 (design, grok-4.7 high): FAIL with two P1 findings (shared concurrency group, cutoff fail-open). Both were fixed
  before the build.
- Round 2 (diff at 8c27d63947e): PASS. No `run:` step interpolates event fields, and the trust-boundary test rejects a
  `run:` step, a pull request head ref and a return to the shared concurrency group.
