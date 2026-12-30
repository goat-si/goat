# Mobile release pipelines on lidge and mac-studio

## Goal

Android and iOS Nightly and Stable releases build on our own runners, only after the exact commit passed full CI and its full native
job, with the publish tokens on GitHub-hosted jobs only. The runbook is
[mobile-release-pipeline.md](../../operations/mobile-release-pipeline.md).

## Baseline & Audit Evidence

Baseline `204e1710d3f`, 2026-12-30.

- Observed: neither workflow had ever run. None of their GitHub Environments exists.
- Observed: the Android build job held the signing key and both publish tokens. The iOS job changed the user's keychain search list
  and a fixed profile file and restored neither.
- Observed: the CI check read only the run title and no native check existed.
- Observed, by reading and by the tests now in `scripts/release/`: the old workflows could not have finished. The iOS FFI manifest
  refused the layout the build writes, the iOS steps named `GOAT2.app` and `GOAT2.ipa`, `altool` had no key file, the Android job had no
  Rust Android targets and no artifact inspectors, and a Nightly with more than one APK failed at the feed.

## Decisions

- One gate script, run first on a hosted runner and again before publishing. It names every problem at once.
- Two Android environments. `goat2-android-release` holds the signing key, `goat2-android-publish` the tokens, so the lidge job cannot ask
  for them. Neither existed, so this costs the owner one more environment.
- Each environment must admit only the branch `goat2` and need another person's approval. The gate checks both. It is an early check: whoever can push a branch can dispatch
  an edited workflow, and only the environment's own rules stop that.
- An FFI run is accepted by its workflow, branch, success and an artifact named after the source commit. Its head commit may differ, because a
  run with the `sha` input is dispatched on the tip of `goat2`.
- The iOS upload stays on mac-studio, where `altool` runs. The wait for TestFlight moved to a hosted job.
- Release scripts come from the workflow's commit, the app from `sha`.
- The release build does not use the slot's Gradle build cache, which pull request builds also write.
- No 24-hour soak for a mobile Stable, unlike desktop: an exact-commit Stable has no Nightly to measure.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `ci/mobile-release-self-hosted-pipeline` | both workflows, gate, signing script, runbook | the pull request head |

## Verification Proofs

- `node --test scripts/release/mobile-*.test.ts scripts/release/native-ios-promote.test.ts` (with ios-release-signing.test.ts) -> all passed. Five deliberate breaks each failed one test.
- The gate against live GitHub on the baseline, read-only -> it accepted the full CI run and refused the missing native runs and environments.
- The Android packaging step and the hosted package check, run together with two stand-in APKs -> passed. A changed FFI manifest was refused.
- An independent plan audit in two rounds -> every finding closed or folded in.
- The signing script with the real `security` command, a scratch keychain and a self-signed certificate -> install and cleanup passed.

NOT RUN: any dispatch of either workflow, real signing, `xcodebuild archive` with the release certificate, any upload, a Gradle or Rust
build on lidge, an iOS build on mac-studio, `aapt2` and `bundletool` on real artifacts.

## Open Gaps

1. The owner creates the three environments with their secrets, the branch rule and a reviewer. `goat2` has no branch protection (observed
   2026-12-30), so the reviewer is the layer that keeps an edited workflow from the secrets.
2. The archive keeps `CODE_SIGN_STYLE=Automatic` with an imported certificate and no Apple account. The first signed dry run has to prove it.
3. mac-studio needs `xcodegen` and the two iOS Rust targets. The job checks both before it builds.
4. If a mac-studio job crashes after signing and the next one fails before its checkout, the leftover search-list entry and profile stay
   until the run after that. Everything secret is in the runner's temporary folder, which the runner empties.
5. If Google Play accepts a bundle but the answer is lost, starting the publish job again fails on the version code that already exists,
   after the GitHub release and the feed are already public. The old workflow had the same order.
6. A lidge slot keeps its home folder between jobs of this repository, so the signing job trusts everyone who can push a branch here.
