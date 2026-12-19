# Native iOS Lane S10 — Review, Git Sheets, and Invented-Surface Deletions

## Goal

Bring the native iOS Review and Git sheet surfaces (`apps/mobile-ios`) to functional and placement parity with the shipping React Native iOS app (`apps/mobile/src`), while deleting invented M4A/M4B surfaces (`DiffViewer`, `GitWrite`, `Notes`, and the invented `Memory` editor):

1. **Review (`TICKET-16`, `U5-01`–`U5-09`)**: Push `ThreadReview` ("Changed files", empty state "No review diffs", section picker, file jump menu, unified diff view, test-file filter persisted in preferences, word-wrap toggle, and line selection -> `ThreadReviewComment` form sheet appending `<review_comment>` drafts). Honor `ThreadReviewSelection.shared` (PR #6569) when opened from a feed turn diff stat. Delete `Features/DiffViewer`.
2. **Git (`TICKET-20`, `U5-31`–`U5-34`)**: Native detent sheets `GitOverview`, `GitCommit`, `GitBranches`, and `GitConfirm` matching RN's `gitActions.ts`, `gitPullAvailability.ts`, and sheet copy/disabled reasons verbatim, using trunk's `GoatGitConfirmAction` route parameter shape (PR #6561). Delete `Features/GitWrite`.
3. **Deletions (`TICKET-22`, `U5-40`)**: Delete `Features/Notes` (plus the `"notes"` preview fixture) and the invented `Features/Memory` editor. Relocate and narrow `M4BRouteRegistry` / `M4BScreenFactory` out of deleted `Features/GitWrite` into `Sources/Navigation/` keeping only `.mediaStudio` working for lane S13b (`.liveView` was already removed by PR #6546 on trunk).

## Plan Table

| Slice | Scope | Closed Rows | Files Owned / Modified | Status |
|---|---|---|---|---|
| 1. Shared Contracts & Routes | Review + Git models, `GoatCoreClientProtocol` fail-closed defaults, `CutoverGatedGoatCoreClient`, `PreviewGoatCoreClient`, `SettingsPreferenceDocument.pullRequestHideTestFiles`, 6 route registrations in `GoatAppDestinations.swift`, deep-link tests | `TICKET-16`, `TICKET-20`, `U5-01`..`U5-09`, `U5-31`..`U5-34` | `Sources/Protocols/GoatCoreReviewAndGitModels.swift`, `Sources/Protocols/GoatCoreClientProtocol.swift`, `Sources/Protocols/CutoverGatedGoatCoreClient.swift`, `Sources/Protocols/PreviewGoatCoreClient.swift`, `Sources/Protocols/PreviewGoatCoreClient+ReviewAndGit.swift`, `Sources/Preferences/SettingsPreferenceDocument.swift`, `Sources/App/Navigation/GoatAppDestinations.swift`, `Tests/GoatMobileiOSTests/GoatNavigationTests.swift` | Done |
| 2. Review Feature | Unified diff parser (including Git C-quoted octal UTF-8 paths), test-file classifier, `<review_comment>` XML formatter, section/file/scroll/selection stores, `ThreadReviewScreen`, `ThreadReviewCommentSheet`, transitional `ReviewLegacyDiffViewerBridge` | `TICKET-16`, `U5-01`..`U5-09` | `Sources/Features/Review/*`, `Tests/GoatMobileiOSTests/ThreadReviewTests.swift`, `Tests/GoatMobileiOSTests/ThreadReviewSnapshotTests.swift` | Done |
| 3. Git Feature | Shared disabled-reason and action-gating logic (`ThreadGitActionsLogic`), feedback store, `GitOverview`, `GitCommit`, `GitBranches`, `GitConfirm` (with full multi-page branch lookup for auto feature-branch naming) | `TICKET-20`, `U5-31`..`U5-34` | `Sources/Features/Git/*`, `Tests/GoatMobileiOSTests/ThreadGitTests.swift`, `Tests/GoatMobileiOSTests/ThreadGitSnapshotTests.swift` | Done |
| 4. Deletions & Registry Cleanup | Delete `Features/DiffViewer`, `Features/GitWrite`, `Features/Notes`, `Features/Memory`, `"notes"` fixture, obsolete tests; relocate & narrow `M4BRouteRegistry` / `M4BScreenFactory` to `.mediaStudio` | `TICKET-22`, `U5-40` | Deleted 4 feature folders + 3 obsolete test files; moved `M4BRouteRegistry.swift` & `M4BScreenFactory.swift` to `Sources/Navigation/`; updated `PreviewGoatCoreFixtures.swift`, `M4BParityRegistryAndTokensTests.swift`, `Wave7EM4ADevSurfacesQualityTests.swift`, `Wave7GM4BDomainSurfacesQualityTests.swift` | Done |

## Baseline & Audit Evidence

- **Base trunk merged**: `origin/goat2_native_ios_trunk` at `8ed13cbd311842297d458df3a76cd74badfc421f` (includes PR #6524 thread chrome, PR #6546 live surfaces, PR #6561 `GoatGitConfirmAction`, PR #6569 `ThreadReviewSelection`, and macOS 27.2 `Date` comparison fix).
- **RN reference sources inspected** (observed in worktree):
  - `apps/mobile/src/Stack.tsx:925-935,1012-1062` (route definitions and detents).
  - `apps/mobile/src/features/review/ReviewSheet.tsx`, `ReviewCommentComposerSheet.tsx`, `reviewModel.ts`, `reviewCommentSelection.ts`, `useReviewDiffData.ts`, `useReviewSections.ts`, `review-section-menu.ts`.
  - `apps/mobile/src/features/threads/git/GitOverviewSheet.tsx`, `GitCommitSheet.tsx`, `GitBranchesSheet.tsx`, `GitConfirmSheet.tsx`, `gitPullAvailability.ts`, `gitSheetComponents.tsx`.
  - `apps/mobile/src/state/use-selected-thread-git-actions.ts`, `apps/mobile/src/state/thread-draft-review.ts`, `apps/mobile/src/state/review.ts`.
  - `packages/goat2-client/runtime/state/gitActions.ts` (disabled reasons and action gating).
- **RN golden captures inspected**: commit `776100126b90c38392779d4d5cc77ab753190de8` (`rn-golden/35886fd52328/INDEX.md`) Light & Dark captures for Review and GitOverview/Git sheets.

## Decisions

1. **Protocol contract & fail-closed default** (per lane rules): Added 9 Review & Git operations to `apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol.swift` with throwing `GoatCoreClientError.coreBindingNotAttached` defaults, forwarded in `CutoverGatedGoatCoreClient.swift`, and implemented with interactive demo state in `PreviewGoatCoreClient+ReviewAndGit.swift`. Live RPC wiring belongs to the live-client lane (M3-INT, PR #6485).
2. **Trunk symbol alignment (PR #6524 / #6561 / #6569)**:
   - Reused trunk's `GoatRoute.gitConfirm(GoatThreadRef, confirmAction: GoatGitConfirmAction?)` without editing `GoatRoute.swift`.
   - Extended trunk's `ChangeRequestTerminology` and `ThreadGitStackedAction` rather than redeclaring duplicates, and named sheet quick actions `GitSheetQuickAction`.
   - Wired `ThreadReviewViewModel` to read and update `ThreadReviewSelection.shared` so feed diff-stat taps open directly on the selected turn's diff without editing feed files.
   - `ThreadChromeDestinations+Navigator.swift` already gates its Git menu `More` and `Review changes` items on `navigator.registry.canDraw(...)`; registering the 6 routes in `GoatAppDestinations.swift` activates them with zero edits to thread chrome.
3. **Transitional bridge for out-of-scope legacy callers**: `Features/Workspace/WorkspacePullRequestSheets.swift:18-36` (`WorkspacePullRequestDiffSheet`, uncalled dead code in non-owned `Features/Workspace`) referenced `DiffViewerViewModel`/`DiffViewerView`, and `Features/PullRequests/PullRequestsComponents.swift:366` referenced `DiffReviewCommentPreviewCard`. Added `Sources/Features/Review/ReviewLegacyDiffViewerBridge.swift` so both compile cleanly without editing forbidden folders while forwarding to `ThreadReviewScreen` (zero invented Diff Viewer UI remains). Documented exact cleanup hooks for those owners.
4. **Independent code review (Round 1)**: Conducted by `codex / gpt-6.1-terra` (`reasoningEffort: xhigh`) on commit `f49c990cd19dd48ea5670fae16330b6949159186`.
   - Reviewer noted the unattached default protocol methods as a production gap; confirmed intentional per lane rules (live host RPC binding is owned by M3-INT / PR #6485).
   - Fixed both actionable P2 items before PR open:
     - Decoded Git C-quoted octal UTF-8 byte sequences and escape sequences in `ThreadReviewDiffParser.swift` (with unit test `testParserDecodesGitOctalUtf8AndEscapedQuotedPaths`).
     - Paginated `loadThreadGitBranches` across all `nextCursor` pages in `GitConfirmViewModel.continueOnFeatureBranch()` before resolving an auto feature branch name (with unit test `testGitConfirmFeatureBranchGenerationReadsAllBranchPages`).
   - Documented the latent P2 on `ReviewLegacyDiffViewerBridge.swift` in the PR hooks for the Workspace / PullRequests owners.

## Active Branches/SHAs

| Branch | Owner (lane) | Scope | Tip / Base SHA (2026-12-19) |
|---|---|---|---|
| `goat2_native_ios_trunk` | Base trunk | Native iOS integration trunk | `8ed13cbd311842297d458df3a76cd74badfc421f` |
| `goat2_nt_ios_s10_review_git` | Lane S10 | Review, Git sheets, and M4A/M4B deletions | `0d495c2f78a37ee8277448386ba417969fb258b7` (pre-devlog commit) |

## Verification Proofs

All checks run on commit `0d495c2f78a37ee8277448386ba417969fb258b7` (observed now):

- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift build --package-path apps/mobile-ios --build-tests -Xswiftc -warnings-as-errors`: **passed** (exit 0, 0 warnings).
- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift test --package-path apps/mobile-ios -j 4`: **passed** — **1,287 XCTest** (30 skipped, 0 failures) + **178 Swift Testing** (25 suites, 0 failures) = **1,465 tests, 0 failures**.
- `cd apps/mobile-ios && DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer xcodebuild -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' -derivedDataPath <lane-derived> ARCHS=arm64 ONLY_ACTIVE_ARCH=YES OTHER_SWIFT_FLAGS='-warnings-as-errors' build`: **BUILD SUCCEEDED** (0 warnings; `ARCHS=arm64 ONLY_ACTIVE_ARCH=YES` passed because trunk's `GhosttyKit.xcframework` contains arm64-only simulator slices).
- Headless Light & Dark UIKit/SwiftUI snapshot renders via `xcodebuild ... -only-testing:GoatMobileiOSTests/ThreadReviewSnapshotTests -only-testing:GoatMobileiOSTests/ThreadGitSnapshotTests test-without-building` on the shared iOS simulator: **TEST EXECUTE SUCCEEDED** (2/2 tests passed; generated 18 Light/Dark PNGs covering `review-empty`, `review-diff`, `review-changed-files`, `review-comment-sheet`, `git-overview-clean`, `git-overview-behind`, `git-commit`, `git-branches`, `git-confirm`); visually inspected against RN golden captures.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: run on final commit after devlog.

`NOT RUN:` Live paired iOS simulator end-to-end against a GOAT Dev host (`scripts/mobile-paired-e2e.ts`) — live `GoatCoreClientProtocol` RPC bindings for Review & Git are owned by M3-INT (PR #6485) and not yet attached in `GoatMobileiOSApp.swift`.
`NOT RUN:` Full `x86_64` generic simulator link — blocked by trunk's arm64-only `GhosttyKit.xcframework` simulator slice; arm64 generic simulator build passed with `-warnings-as-errors` (0 warnings).

## Open Gaps / Missing Host Calls (for M3-INT / PR #6485)

The 9 `GoatCoreClientProtocol` methods added in `apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol.swift` currently throw `coreBindingNotAttached` in production until M3-INT attaches the live host client:

1. `loadThreadReview(thread:)` — RN: `apps/mobile/src/features/review/useReviewSections.ts:58` (`reviewEnvironment.diffPreview`), `apps/mobile/src/features/review/useReviewDiffData.ts:186` (`reviewEnvironment.diffFilePatch`).
2. `appendReviewCommentDraft(thread:formattedComment:)` — RN: `apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:210` -> `apps/mobile/src/state/thread-draft-review.ts:17` (`appendReviewCommentToDraft`).
3. `loadThreadGitStatus(thread:)` — RN: `apps/mobile/src/features/threads/git/GitOverviewSheet.tsx:133` (`useEnvironmentQuery`) / `apps/mobile/src/state/use-selected-thread-git-actions.ts:80,152` (`vcsEnvironment.refreshStatus`).
4. `loadThreadGitBranches(thread:cursor:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:79,253` (`vcsEnvironment.readRefs`).
5. `runThreadGitAction(thread:input:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:99,438,445` (`vcsActionManager.runStackedAction`).
6. `pullThreadGitBranch(thread:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:84,410,415` (`vcsEnvironment.pull`).
7. `createThreadGitBranch(thread:branchName:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:82,338` (`vcsEnvironment.createRef`).
8. `checkoutThreadGitBranch(thread:branchName:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:81,303` (`vcsEnvironment.switchRef`).
9. `createThreadGitWorktree(thread:input:)` — RN: `apps/mobile/src/state/use-selected-thread-git-actions.ts:83,373,382` (`vcsEnvironment.createWorktree`).


---

## 2026-12-19 Pass 7 Follow-up (`goat2_nt_ios_s10_pass7`, after PR #6596 merged at `6b68dd11ab`)

### Pass 7 Plan & Commit Table (red-first, one commit per row)

| Row | Severity | Commit | Summary |
|---|---|---|---|
| `P7T2a-01` | P0 | `6322d8cef2` | Removed fabricated compact iPhone `Changed files` button and `.sheet`; gated auxiliary pane strictly on split-view regular width (`isSplitView && horizontalSizeClass == .regular`). |
| `P7T2a-02` | P0 | `3ee7529906`, trunk-merge follow-up | Removed all `openURL` / Safari fallbacks from `GitOverviewSheetView` and `ThreadReviewScreen`; merged `origin/goat2_native_ios_trunk` (`49640fb07ab6`, S12 `#6574`) and wired `View PR` (Git overview + Review screen), linked PRs, and `ThreadGitChromeBridge` directly through `PullRequestLinkParser.route(fromURL:environmentId:projectId:threadId:)` gated on `navigator.canOpen(.pullRequest)` (hidden when URL does not parse or route cannot open). Checked `ReviewLegacyDiffViewerBridge.swift` consumers: `Features/Workspace/WorkspacePullRequestSheets.swift:20,24,34` is the sole remaining consumer. |
| `P7T2a-03` | P1 | `921200b0c9` | Ordered `ThreadReviewScreen` trailing toolbar `[ellipsis, git]` (matching RN golden `ThreadReview--empty-no-review-diffs.png`), gated quick action on `isRepo`/`gitPullSupported`/`canWriteSourceControl`, disabled `"Review changes"` when `!isRepo`, and formatted branch/status via `compactMenuBranchLabel` + compact status. |
| `P7T2a-04` | P1 | `31ff055f7b` | Added split-view leading `"Back to chat"` button (popping stack or selecting `.thread(.existing)`), plus per-file `Viewed` toggle auto-collapsing on mark viewed, scoped per `(thread, sectionID)` (`ThreadReviewSectionKey`). |
| `P7T2a-05` | P1 | `0df711d4b8` | Added `ThreadReviewCommentViewModel`, auto-focus (`didMoveToWindow` + `@FocusState`), bottom-left `+` (`Add image`) `PhotosPicker` (iOS + macOS), native iOS `UITextView` image paste (`ReviewCommentPasteTextView` with Korean IME `markedTextRange` guard & HEIC->JPEG transcoding), and inline 60×60 attachment strip. |
| `P7T2a-06`, `P7T1b-05` | P1 | `e5fdd54255` | Added S10's half via `ThreadGitChromeBridge` (`confirmGitAction`, `runGitAction`, `pullBranch`, `openChangeRequest`, `hasActionableGitMenuEntry`) and inert-menu / `.gitConfirm` guards on `ThreadReviewScreen`; named exact one-line hooks for the Thread Chrome / Workspace lane. |
| `P7T2a-07` | P1 | `8273c5352d` | Added `Link pull request` row/prompt and `Linked pull requests` section (`GitOverviewLinkedPullRequestsSection`) with in-app `.pullRequest` navigation (never Safari) and always-active `.contextMenu` (`Copy link`, `Watch`/`Stop watching`, `Unlink`/`Dismiss`). |
| `P7T2a-08` | P1 | `5a985b2b04` | Suppressed looping `Retry` button in `GitSheetLoadErrorCard` when `GoatCoreError.coreBindingNotAttached` is thrown across all 4 Git ViewModels (`load()` and `refresh()`). |
| `P7T2a-09` | P2 | `506b004b8c` | Replaced inline custom headers on `GitOverview`, `GitCommit`, and `GitBranches` with `GitNativeSheetHeaderModifier` (native glass sheet navigation bar + circular `xmark` close on `GitCommit`); kept `GitConfirm` headerless per RN `Stack.tsx:1052-1060`. |
| Review R1/R2 polish | P1/P2 | `a5c1321bdd`, `df9c15168f` | Addressed all Round 1 `antigravity / gemini-4-neon` (`xhigh`) review findings (iOS `UITextView` paste, HEIC transcoding, macOS `PhotosPicker`, per-thread viewed/collapsed isolation, `refresh()` unattached retry suppression, `hasThread`/`.gitConfirm` guards, unlocked linked-PR `.contextMenu`, Korean IME `markedTextRange` guard, `didMoveToWindow` focus, multi-image paste). Round 2 approved with 0 P0, 0 P1 blockers. |

### Pass 7 Additional Host Calls (for M3-INT / PR #6485)

4 additional fail-closed `GoatCoreClientProtocol` methods added in Pass 7 (throwing `coreBindingNotAttached` by default, forwarded in `CutoverGatedGoatCoreClient`, backed in `PreviewGoatCoreClient+ReviewAndGit`):

10. `appendReviewCommentDraft(thread:formattedComment:attachments:)` — RN: `apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:210-215` -> `apps/mobile/src/state/thread-draft-review.ts:17`.
11. `linkThreadPullRequest(thread:reference:)` — RN: `apps/mobile/src/features/threads/useLinkedPullRequestActions.ts:48,82` (`threadEnvironment.linkPullRequest`).
12. `unlinkThreadPullRequest(thread:url:)` — RN: `apps/mobile/src/features/threads/useLinkedPullRequestActions.ts:49,83` (`threadEnvironment.unlinkPullRequest`).
13. `setThreadPullRequestWatch(thread:url:watching:)` — RN: `apps/mobile/src/features/threads/useLinkedPullRequestActions.ts:50` (`threadEnvironment.watchPullRequest`).

### Pass 7 Verification Proofs (merged trunk `49640fb07ab6`)

- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift build --package-path apps/mobile-ios --build-tests -Xswiftc -warnings-as-errors`: **passed** (exit 0, 0 warnings).
- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift test --package-path apps/mobile-ios -j 4`: **passed** (0 failures across all XCTest + 182 Swift Testing tests in 26 suites).
- Generic `arm64` iOS Simulator `xcodebuild` (`ARCHS=arm64 ONLY_ACTIVE_ARCH=YES SWIFT_TREAT_WARNINGS_AS_ERRORS=YES CODE_SIGNING_ALLOWED=NO`), headless Light & Dark snapshot renders on `GOAT Dev iPhone` (18 PNGs), and `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` (`0 finding(s)`): verified on final PR head.

---

## 2026-12-19 Pass 9 Follow-up (`goat2_nt_ios_s10_pass9`, PR #6672, from trunk `ca7a619aecf8`)

| Row | Severity | Commit | Summary |
|---|---|---|---|
| `P9T2-01` | P2 | `9bca7aab46`, `59c58b3dd5` | Wrapped attached thumbnails in `ThreadReviewCommentSheet` in a preview button opening `ThreadReviewCommentImagePreview` (full-screen paged zoomable image preview with filename header, `n / total` badge, 44pt close button, vertical swipe-to-dismiss with `@GestureState` cancel safety, per-page zoom reset, preserved `lastPresentedID` across dismissal, and keyboard dismissal), backed by `ThreadReviewCommentViewModel.previewedAttachmentID` (cleared on dismiss, removal, and submit). Added `review-comment-preview-{light,dark}.png` snapshots. |
| `P9T2-02` | P2 | `aa47898f02` | Confirmed RN `apps/mobile/src/features/threads/git/GitOverviewSheet.tsx:329` uses `point.topleft.down.curvedto.point.bottomright.up` for `"Branches & worktrees"`; updated `GitOverviewSheetView.swift:169` from `arrow.triangle.branch` with a red-first regression test. |

### Pass 9 Verification Proofs (`59c58b3dd5`, base `ca7a619aecf8`)

- Independent review: fresh `antigravity / gemini-4-neon` (`xhigh`) — Round 1 (`58ddd137b9`, 3 P1s fixed in `59c58b3dd5`) + Round 2 **Approved** (0 P0, 0 P1).
- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift build --package-path apps/mobile-ios --build-tests -Xswiftc -warnings-as-errors`: **passed** (0 warnings).
- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift test --package-path apps/mobile-ios -j 4`: **1,656 XCTest** (36 skipped, 0 failures) + **210 Swift Testing** in 36 suites (0 failures) = **1,866 tests, 0 failures**.
- Generic `arm64` iOS Simulator `xcodebuild` (`ARCHS=arm64 ONLY_ACTIVE_ARCH=YES SWIFT_TREAT_WARNINGS_AS_ERRORS=YES CODE_SIGNING_ALLOWED=NO`): **`** BUILD SUCCEEDED **`** (0 warnings).
- Headless Light & Dark snapshots on `GOAT Dev iPhone` (`ThreadReviewSnapshotTests`, `ThreadGitSnapshotTests`, simulator shut down after): **2/2 passed**, 20 PNGs.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: **`0 finding(s)`**.
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).

---

## 2026-12-19 Per-Thread Git Action Progress (`goat2_nt_ios_s10_git_progress`, PR #6676, merged trunk `be027a74434`)

Split part (a) with S6 (Thread Chrome), commits `4fc3cdeb97`, `66ce98c770`, `acd8f5e727`:
- Added `ThreadGitActionProgress` (`.idle`, `.running(label:startedAt:lastOutputLine:)`, `.success(title:description:prUrl:)`, `.failure(ThreadGitActionFailureMessage)`) and store-wide monotonic token-guarded 5 s success auto-dismiss on `ThreadGitActionFeedbackStore` (never reusing tokens across `clearAll()`, preserving all existing failure APIs for `ThreadGitActionFailureBanner`).
- Wired `ThreadGitChromeBridge.actions` (`pullBranch`, `runGitAction`), `GitOverviewViewModel` (including `refresh()` cancel & active-action guards), `GitBranchesViewModel` (`createBranch`, `createWorktree`, `checkoutBranch`, `loadMore()` cancel & active-action guards), `GitCommitViewModel`, `GitConfirmViewModel`, and `ThreadReviewViewModel` through `beginRunning` -> `recordSuccess` / `recordFailure` / `dismissIfCurrent`.
- Added red-first unit tests in `ThreadGitActionProgressTests.swift` (5 tests, zero sleeps) covering running/success/5 s auto-dismiss, elapsed formatting, superseded action stale-token rejection, `clearAll()` token non-collision, failure-after-success timer cancellation, `CancellationError` handling, `GitOverviewViewModel.refresh()`, `GitBranchesViewModel`, and `ThreadGitChromeBridge`.
- Independent review: fresh `antigravity / gemini-4-neon` (`xhigh`) — Round 1 (`4fc3cdeb97`, 3 P1s fixed in `66ce98c770`) + Round 2 (0 P1s; `!$0.isCurrent` test typo fixed in `acd8f5e727`).
- Verification (post-merge `be027a74434`): re-verified `swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test -j 4`, generic `arm64` iOS Simulator `xcodebuild` (`SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`), 10 headless Git Light & Dark PNGs on `GOAT Dev iPhone`, and `check-discipline.ts`.
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).

---

## 2026-12-19 Pass 11 Follow-up (`goat2_nt_ios_s10_pass11`, merged trunk `d2becc1c1a74` incl. `#6676`)

| Row | Severity | Commit(s) | Summary |
|---|---|---|---|
| `P11O-02` | P2 | `8b4db8ba85`, R1 polish | Added `ThreadGitActionOutcome.description`, `ThreadGitActionProgressEvent` (`.phaseStarted`, `.hookStarted`, `.hookOutput`, `.hookFinished`), streaming `runThreadGitAction(thread:input:onProgress:)` on `GoatCoreClientProtocol` / `CutoverGatedGoatCoreClient` / `PreviewGoatCoreClient+GitProgress`, and `ThreadGitActionFeedbackStore.applyProgressEvent`. Updated `GitOverviewViewModel.refresh()` to enter `.running("Refreshing source control status")` and show a sheet-local connection-error card (with 44×44 pt dismiss button) on error instead of posting a failure banner. |
| `P11O-03` | P2 | `1680343be8` | Unified all 16 Git and Review `recordFailure` sites to `ThreadGitActionFeedbackStore.defaultFailureTitle` (`"Git action failed"`) with the error/reason string as `description` (matching RN `use-selected-thread-git-actions.ts:242-245,269-272`). |

---

## 2026-12-19 Keeper Walk Fixes (`goat2_nt_ios_s10_walk_fixes`, base `43990e933900` incl. `#6692`)

- **Item 1 (Stale header Git menu quick action after action completes)**:
  - **S10 / Preview fixes**: Updated `PreviewGoatCoreClient+ThreadChrome.swift` to read `reviewAndGit.statusByThread[threadID]` so `loadThreadChrome` reflects post-action Git mutations (`runThreadGitAction`, `pullThreadGitBranch`, branch/worktree ops) instead of returning a hardcoded `ThreadGitStatusSummary`. Preserved `projectId`, `repository`, and `linkedPullRequests` across all preview Git mutations via `PreviewReviewAndGitBacking.updatingStatus(...)`. Added `@Observable` `ThreadGitActionFeedbackStore.statusRevision(for:)` + `recordStatusChange(for:)` (bumped on every `recordSuccess` and branch/worktree mutation in `GitBranchesViewModel`) and optional `onStatusDidChange: (@MainActor () -> Void)? = nil` on `ThreadGitChromeBridge.actions(...)`.
  - **Thread Chrome lane (S6) routing note**: `apps/mobile-ios/Sources/Features/Thread/ThreadDetailView.swift:174-176` only triggers `await chrome.load()` via `.task(id: viewModel.threadID)` when a thread opens and does not reload on Git completion. Observing `ThreadGitActionFeedbackStore.shared.statusRevision(for: threadRef)` in `.task(id:)` (or passing `onStatusDidChange` to `ThreadGitChromeBridge.actions`) completes the live reload.
- **Item 2 (Preview Git action failure path)**:
  - Seeded `"thr-pen-route"` (`Direct Tailscale Route Diagnostics`, branch `feat/tailscale-route-probe`, clean, 2 commits ahead, `linkedPullRequests: []`) in `PreviewReviewAndGitBacking+PullRequestFixtures.swift` and added `demoActionFailure(for:action:)` throwing live-equivalent `GoatCoreError.rpcFailure(message:)` on push/PR actions so the uniform `"Git action failed"` toast and banner can be walked on a simulator without demo-only error types.
- **Tests**: Added red-first `ThreadGitWalkFixesTests.swift` covering both items (`thr-ci-nightly` Commit & push -> chrome reload flips quick action from `.runAction(.commitPush)` to `.openChangeRequest`, `statusRevision`, `onStatusDidChange`, branch checkout revision bump; `thr-pen-route` header bridge `.createPR` and `GitOverviewViewModel` `.push` -> `"Git action failed"` toast & banner).
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).

---

## 2026-12-19 Create-PR View PR & Linked PR Row Fix (`goat2_nt_ios_s10_create_pr_view_row`, base `d55ddaf7002` incl. `#6716`, `#6714`)

- **Root causes (both Preview data and sheet/ViewModel live-wire parity):**
  1. **Preview data (`PreviewGoatCoreClient+ReviewAndGit.swift`, `PreviewReviewAndGitBacking+PullRequestFixtures.swift`)**: `sampleDirtyGitStatus()` (seeded for M3-A `"thr-ios-scaffold"` and default fallback) had `projectId: nil` and `repository: nil` (despite `PreviewThreadRecords.swift:76` assigning `"thr-ios-scaffold"` to `PreviewGoatCoreFixtures.goatProjectID`), and `.createPR`/`.commitPushPR` created `ThreadGitPullRequestInfo` without `projectId`/`repository` and without adding the created PR to `updated.linkedPullRequests` (whereas live `git_run_action` links created PRs to the thread in `crates/goat2-host-forge/src/forge/host/git_ops.rs:95`, `forge_wiring.rs:2605`). Fixed `sampleDirtyGitStatus()` with `goatProjectID` + `"goat-si/goat"`, resolved unseeded threads' `projectId` from `PreviewThreadRecord.projectID`, populated live-shape `repository`/`projectId` on created PRs, and linked newly created PRs into `updated.linkedPullRequests` via `linkingCreatedPullRequest(...)`. Also preserved `hasWorkingTreeChanges` in `pullThreadGitBranch`.
  2. **Sheet/ViewModel rule (`GitOverviewViewModel.swift`, `ThreadReviewViewModel.swift`)**: On the real wire (`packages/contracts/src/git.ts:215-274`), `VcsStatusResult` has no `projectId` field; RN's `GitOverviewSheet.tsx:118-121` resolves `projectId` from the thread (`useOpenPullRequest.ts:71-72`). Added `fallbackProjectId` resolution via `client.loadThreadChrome(threadID:)` when `status.projectId` and `status.pr?.projectId` are absent so `"View PR"` and linked PR rows never disappear on a live-wire status payload.
- **Tests & Headless Captures:** Added 2 red-first tests in `ThreadGitWalkFixesTests.swift` (both verified RED before fixes, GREEN after) plus `git-overview-after-create-pr-{light,dark}.png` in `ThreadGitSnapshotTests.swift`.
- **`P14B-06` (Unseeded Preview thread agreement):** Unified `PreviewGoatCoreClient.loadThreadChrome(threadID:)` onto the same `previewGitStatusUnsafe(for:)` source as `loadThreadGitStatus` (backed by `PreviewReviewAndGitBacking.sampleUnseededGitStatus`, removing the separate hardcoded `goat/thread-chrome` branch and unused `status(for:)`), with red-first test `testUnseededPreviewThreadsAgreeBetweenThreadChromeAndGitOverview` covering `thr-page2-markdown` and `thr-page2-push`.
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).

---

## 2026-12-19 Pass 15 Follow-up (`goat2_nt_ios_s10_pass15`, base `eff3c556a89` incl. `#6729`, `#6736`)

- **`P15C-03` (P1) + `P10T1-04` (External browser fallback for View PR and linked PR rows):**
  - Matched RN `apps/mobile/src/features/threads/git/GitOverviewSheet.tsx:151-182,290-299,354-367`, `apps/mobile/src/features/threads/LinkedPullRequestList.tsx:85-95`, `apps/mobile/src/native/useOpenPullRequest.ts:26-42`, and `apps/mobile/src/lib/openExternalUrl.ts:66-114`.
  - Added `ThreadGitPullRequestDestination` (`.inApp(GoatRoute)` / `.externalBrowser(URL)`), fail-closed `ThreadGitPullRequestRouting.allowedExternalWebURL(_:)` (`http://`/`https://` only; rejects non-web schemes, embedded credentials, whitespace padding, and ASCII control chars), and `destination(...)` preferring in-app `.pullRequest` when parseable and registered and falling back to external browser otherwise.
  - Updated `GitOverviewViewModel`, `GitOverviewSheetView`, `GitOverviewLinkedPullRequestsSection`, `ThreadReviewViewModel`, `ThreadReviewScreen`, and `ThreadGitChromeBridge` (optional `openExternalURL:` closure for S6) so `View PR` never hides and linked PR rows are always tappable buttons, opening in-app first, falling back to SwiftUI `@Environment(\.openURL)` when no in-app route can take it (missing `projectId`, unsupported forge, or unregistered `.pullRequest`), and showing `"Unable to open PR"` only for disallowed/unopenable URLs.
- **`P15C-04` (P2, Pull-to-refresh chrome sync):**
  - Updated `GitOverviewViewModel.refresh()` to call `feedbackStore.recordStatusChange(for: thread)` on successful refresh (and not on error/cancellation), matching RN `use-selected-thread-git-actions.ts:65-72,152-160` so `ThreadDetailView`'s cached chrome reloads when branch/PR state changed outside the app.
- **Tests:** Added red-first `ThreadGitPass15Tests.swift` (verified RED before fixes) and updated legacy `P7T2a-02` assertions in `ThreadGitTests.swift` and `ThreadReviewTests.swift`.
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).

---

## 2026-12-19 Pass 17 Follow-up (`goat2_nt_ios_s10_pass17`, base `37070b75aa3` incl. `#6747`)

- **`P17B-09` (P3, `ThreadReviewScreen` `openURL` refusal alert):**
  - Updated `ThreadReviewScreen.swift` to open external PR URLs through `openURL(url) { accepted in if !accepted { viewModel.reportOpenPRFailed() } }` (matching `GitOverviewSheetView.swift:296-302`) and present `.alert(...)` with RN's `"Unable to open <shortLabel>"` / `"The <singular> could not be opened."` copy (`GitOverviewSheet.tsx:179-181`).
  - Added `alertTitle`, `alertMessage`, `isAlertPresented`, and `reportOpenPRFailed()` on `ThreadReviewViewModel` (also triggered when `runQuickGitAction` hits a disallowed URL or missing opener).
  - Verified zero `Date` `<=`/`>=` comparisons in `Features/Git/` and `Features/Review/`.
  - Added red-first tests in `ThreadGitPass15Tests.swift` (verified RED before fixes).
- `NOT RUN:` Live paired iOS Simulator E2E against a real GOAT host (M3-INT live bindings); local `x86_64` simulator link (`GhosttyKit.xcframework` is `arm64`-only for simulator; hosted `Native iOS build and tests` covers CI).
