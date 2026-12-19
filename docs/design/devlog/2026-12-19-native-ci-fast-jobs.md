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
- pull_request with no branch filter, never pull_request_target, because the jobs build pull request code. A pull
  request gets the jobs once its base branch contains the workflow files (the run uses the merge commit's copy), so
  the iOS trunk's stacked pull requests are covered after goat2 is merged into that trunk or the trunk lands. Drafts and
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
- origin/goat2's Android sources did not compile before #6522: GitWriteComponents.kt:295 passed a trailing lambda to
  GitSwitchRow, whose last parameter is modifier. Observed in CI run 50417588140 on the iOS trunk, whose Android tree
  differed from goat2 only by string resources and one test. The Android trunk merge (#6522, 67b5a7b11ab) made goat2's
  Android tree identical to the trunk tree that passes below (tree 458ffd2190f).
- Maven Central returned HTTP 429 to a hosted runner once (run 50416553142). Warm caches from goat2 reduce this.
- Each pull request run builds the merge with the base's current tip, so test counts move as a trunk moves.

## Verification
Throwaway pull requests #6539 (base goat2_native_ios_trunk) and #6540 (base goat2_native_android_trunk) each carried
only their own workflow file and .github/actionlint.yaml on top of the trunk. Both are closed and their branches deleted.
- iOS green, run 50419550322: 5 min 51 s total (swift build 2:31, swift test 0:23 with 585 tests, 7 skipped, 0 failures,
  iOS Simulator build 2:17). Only the iOS workflow started.
- iOS red, run 50420550394: a String assigned to an Int in GoatTokens.swift failed swift build after 1 min 8 s.
- Android green, run 50419560484: 4 min 12 s total, cold caches (BUILD SUCCESSFUL in 3m 51s; preview 248, dev 247,
  production 247 tests, 0 failures). Only the Android workflow started.
- Android red, run 50420556937: the same error in MainActivity.kt failed all three Kotlin compiles after 3 min 12 s.
- Earlier runs fixed the README scheme name (run 50416553097) and the Kotlin compiler out-of-memory at 2 GB (run
  50416564585).
- Local: actionlint on the three changed workflow files and .github/actionlint.yaml, scripts/check-workflow-pins.py, and
  check-discipline.
NOT RUN: a run triggered by a pull request that changes only app files (before landing, every proof run also changed
the workflow file); the goat2 push run that saves the Android caches (it first happens after landing); a local build of
either app (this machine was under heavy load).
