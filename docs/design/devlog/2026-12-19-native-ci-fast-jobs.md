# Native CI fast jobs

## Goal
Every pull request that changes apps/mobile-ios or apps/mobile-android, on any base branch, is compiled and unit-tested
by GitHub-hosted CI, so lanes without Xcode or an Android toolchain still get a compile verdict.

## Baseline & Audit Evidence
- Baseline origin/goat2 efd8f4e4ef2: no workflow names mobile-ios, mobile-android, swift build or gradlew (observed with
  git grep). ci.yml runs pull_request only for goat2/main bases (observed), and native pull requests target trunk
  branches (observed with gh pr list).
- Hosted images (runner-images READMEs, 2026-12-19): xcode-27 is arm64 macOS 27.0.1 with Xcode 27.0, 27.1 (default),
  27.2 and 27.3 (release candidate); macos-26 has Xcode 26.x only. Lanes build with Xcode 27.x (reported by the
  coordinator).

## Decisions
- Two workflows outside ci.yml: ci.yml never runs for trunk-based pull requests, and a workflow-level paths filter
  starts no runner when an app is untouched, so an Android-only change never starts the macOS job.
- pull_request with no branch filter, never pull_request_target, because the jobs build pull request code. Drafts and
  Dependabot PRs skip until a ci:run or ci:full label, like the ci.yml fast checks. Only that label event runs the job,
  and label-event runs get their own concurrency group, so a label change never cancels a running build.
- The iOS job covers the SwiftPM package: every source except the @main app shell in Sources/AppEntry, which
  Package.swift excludes. Compiling that shell needs the xcodegen project, which the hosted image does not provide.
- iOS: Xcode 27.2 pinned with DEVELOPER_DIR. swift build with warnings as errors, swift test, and a generic iOS
  Simulator xcodebuild build, because swift test on the macOS host never compiles the canImport(UIKit) code. The
  package scheme is GoatMobileiOS (xcodebuild -list), not the GoatMobileiOSCore named in the app README. No cache.
- Android: JDK 17, assemblePreviewDebug and the three debug variants' unit tests. The Gradle and Kotlin heap is raised
  to 4 GB on the command line, because the Kotlin compiler ran out of memory at the app's 2 GB on the Android trunk.
  Caches are restore-only on pull requests and saved by a goat2 push. The repository's 10 GB cache budget is shared
  with the Windows release caches (infrastructure coordinator).

## Findings
- origin/goat2's Android sources do not compile: GitWriteComponents.kt:295 passes a trailing lambda to GitSwitchRow,
  whose last parameter is modifier. Observed in CI run 50417588140 on the iOS trunk, whose Android tree differs from
  goat2 only by string resources and one test.
- Maven Central returned HTTP 429 to a hosted runner once (run 50416553142). Warm caches from goat2 reduce this.

## Verification
Proof runs and durations are recorded in the pull request description.
