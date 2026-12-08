# PR Evidence: iOS Simulator screenshot rule for mobile PRs

## Goal
Every PR that changes production code under `apps/mobile/` shows that its exact head boots in the iOS
Simulator past the splash screen, and every TestFlight upload passes a Release simulator boot gate first.
Owner directive 2026-12-08, after #4433 (`Intl.PluralRules` in `apps/mobile/src/i18n/safeGT.ts`) crashed the
Hermes splash screen in TestFlight Build 29945313.

## Baseline & Audit Evidence
Baseline `origin/goat2` 0b47d89156 (inferred from reading `.github/scripts/pr-evidence.cjs` at that commit):
- Every non-test file under `apps/mobile/` already required a screenshot, so `safeGT.ts` was not missed by path.
- The gaps: a maintainer "no UI change" comment waived the check, any image syntax counted as evidence (no tie to
  the head, no check that the image exists), and the failure text never asked for a simulator boot.
- `log stream` has no `error` level (observed: `log help stream` lists default, info, debug).

## Decisions
- Mobile production changes fail with `missing_mobile_simulator_screenshot`. Only a
  `scripts/pr-evidence-upload.sh` asset for the exact head (`pr/<n>/<head12>-<name>`), rendered outside code and
  confirmed to exist with `repos.getContent` at its asset commit, counts. A new push needs a new upload.
- The `ui-screenshot-waived` label still waives (maintainer action); docs limit it to zero runtime change.
  A "no UI change" comment no longer waives mobile; web and desktop keep it.
- Forks without push access get a maintainer upload. A typed head-SHA attestation was tried and removed after
  Terra round 2 showed it accepted broken or code-block images.
- Mobile exemptions are narrow: root `e2e/` and `snapshots/`, `__tests__`, `__snapshots__`, `*.test.*`, `.snap`,
  Markdown and `modules/*/go`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ci_ios_sim_screenshot_rule` | ci_ios_sim_screen lane | PR Evidence rule, AGENTS.md, RELEASE.md, TestFlight runbook, this entry | pushed, coordinator opens the PR (2026-12-08) |

## Verification Proofs
Observed on 121dacfa55:
- `node --test .github/scripts/pr-evidence.test.cjs` -> 11 pass, 0 fail (new mobile tests failed before each fix).
- `bash scripts/test-pr-evidence-upload.sh` -> exit 0; `actionlint .github/workflows/pr-evidence.yml` -> exit 0.
- `pnpm run check:ratchets` -> exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- The workflow's github-script body, run against a mocked API: head upload that exists passes; 404, stale head,
  unrelated image, typed attestation and indented upload fail with the mobile message; a 500 fails the job.
- The runbook gate block passes `bash -n` and `shellcheck`.
- Terra (gpt-6.1-terra, xhigh) review: round 1 FAIL (2 P1), round 2 FAIL (1 P1, 2 P2); all fixed red-first after
  round 2 (repo rule: at most two rounds).

NOT RUN: the simulator gate on a real Release build (no full Xcode on the lane Mac); the PR Evidence job in
GitHub Actions.

## Open Gaps
1. Run the runbook gate once on a Mac with Xcode and confirm `simctl bootstatus -b`, the `launchctl list`
   `UIKitApplication:<bundle id>` check and the React Native error predicate behave as written.
2. CI cannot prove what an uploaded image shows; reviewers still look at it.
