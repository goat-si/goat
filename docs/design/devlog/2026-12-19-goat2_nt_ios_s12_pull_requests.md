# Lane S12: Native iOS Pull Requests (`goat2_nt_ios_s12_pull_requests`)

- **Date:** 2026-12-19
- **PR:** #6574 targeting `goat2_native_ios_trunk` (merged `origin/goat2` for `.github/workflows/native-ios.yml` and trunk `e535fb231f`)
- **RN Truth:** `origin/goat2` (`apps/mobile/src/features/pull-requests/**`, `apps/mobile/src/features/threads/ThreadPullRequestsSheet.tsx`, `apps/mobile/src/Stack.tsx`)
- **Toolchain note:** Local Mac has Command Line Tools only (no Xcode); `/Library/Developer/CommandLineTools/usr/bin/swift-package` crashes with `dyld` symbol-not-found in `BuildServerProtocol.framework`. Authoritative builds and tests run on the hosted `Native iOS build and tests` workflow (Xcode 27.2).

## Plan Table (P -> A -> B -> C -> D)

| Slice | Scope | Audit Rows & Pass-5 Routes | Files | Status |
|---|---|---|---|---|
| 1. Foundation | Route params, 33 PR V2 protocol methods & throwing defaults, CutoverGated forwarders, Preview fixtures, preferences & review-draft persistence, query/filter/activity/target-seeker rules, shared coordinator & UI components | Route params for all 13 PR routes, `U5-25`, `U5-30`, `P6G4-10`, M3-INT host seam | `Sources/Navigation/GoatPullRequestRouteParams.swift`, `Sources/Navigation/GoatRoute.swift`, `Sources/Protocols/GoatCorePullRequestV2*.swift`, `Sources/Protocols/GoatCoreClientProtocol*.swift`, `Sources/Protocols/CutoverGatedGoatCoreClient*.swift`, `Sources/Protocols/PreviewGoatCoreClient*.swift`, `Sources/Features/PullRequests/{PullRequestPreferencesStore,PullRequestQueryAndFilterRules,PullRequestCoordinatorStore,PullRequestsSharedComponents}.swift` | Done |
| 2A. List, Filter Search & Thread PRs | RN pushed `PullRequests`, Views/Filters/Env/State/Involvement/Labels/Author menus, delete Watch/Done/chips, stats hydration (`loadPullRequestListStats`), `PullRequestFilterSearch` (0.75+large sheet), `ThreadPullRequests` (0.55+large sheet) | `TICKET-19`, `U5-23`, `U5-24`, `U5-25`, `P6G4-05` (call site), routes `PullRequests`, `PullRequestFilterSearch`, `ThreadPullRequests` | `Sources/Features/PullRequests/{PullRequestsState,PullRequestsViewModel,PullRequestsListFiltersView,PullRequestsComponents,PullRequestsView,PullRequestFilterSearchView,ThreadPullRequestsSheetView}.swift` | Done |
| 2B. Detail, Overview, Activity, Edit, Labels, Reviewers | Pushed `PullRequest` with shared `PullRequestIdentityHeaderView` above Overview/Guide/Activity tabs, capability-gated 10-item header menu, live checks (`loadPullRequestChecks`), stack merge + checks/conflicts actions, Activity timeline + filters, Edit/Labels/Reviewers 0.75+large sheets | `TICKET-19`, `U5-26`, `U5-27`, `U5-29`, `P6G4-01`, `P6G4-04`, `P6G4-06..09`, `P6G4-13`, routes `PullRequest`, `PullRequestEdit`, `PullRequestLabels`, `PullRequestReviewers` | `Sources/Features/PullRequests/{PullRequestDetailViewModel,PullRequestDetailView,PullRequestIdentityHeaderView,PullRequestOverviewContentView,PullRequestActivityContentView,PullRequestEditView,PullRequestLabelsView,PullRequestReviewersView}.swift` | Done |
| 2C. Guide, Files Sheet, File Diff & Wave 12E Review Mount | `Guide` tab + `PullRequestGuideStop` (Finish tour pops all stops), `PullRequestFiles` (0.6+large sheet), `PullRequestFile` mounting Wave 12E `PRInlineReviewDiffContent` + closing 12E PR #6528 gaps + `PullRequestDiffTargetSeeker` unbounded pagination/focus/retry/anchor scrolling | `TICKET-19`, `U5-27`, `U5-28`, `U5-30`, PR #6528 14-item gap, `P6G4-02`, `P6G4-03`, `P6G4-04`, `P6G4-11`, routes `PullRequestGuideStop`, `PullRequestFiles`, `PullRequestFile`, `PullRequestDiscussion`, `PullRequestInlineComment`, `PullRequestReview` | `Sources/Features/PullRequests/{PullRequestGuideView,PullRequestFilesSheetView,PullRequestFileScreenView,PullRequestReviewRouteScreens}.swift`, `Sources/Features/ReviewAndDecisions/PRInlineReviewDiffContent.swift` | Done |
| 3. Registration, Pass-6 Fixes & Reviews | Register all 13 routes in `GoatAppDestinations.swift`, Pass-6 P0/P1 fixes, Terra `xhigh` Round 1 & Round 2 fixes, unit tests + opt-in Light/Dark `ImageRenderer` snapshot tests, hosted `Native iOS build and tests` green | Pass-5 13 UNREGISTERED PR routes -> REGISTERED, Pass-6 `P6G4-01..15` | `Sources/Features/PullRequests/PullRequestsDestinations.swift`, `Sources/App/Navigation/GoatAppDestinations.swift`, `Tests/GoatMobileiOSTests/S12PullRequests*.swift`, `PullRequestsViewModelTests.swift`, `Wave7EM4ADevSurfacesQualityTests.swift` | Done |

## Pass-6 Audit Closure (`P6G4-01..P6G4-15`)

- `P6G4-01` (P0): Closed — `PullRequestDetailView` "Changed files" switches to Overview and scrolls via `ScrollViewReader` to `.id("pr-overview-files")` instead of opening `.pullRequestFiles`.
- `P6G4-02` (P0): Closed — `PullRequestFilesSheetView` uses `[.fraction(0.6), .large]`; `PullRequestReviewRouteScreens` uses `[.fraction(0.75), .large]`.
- `P6G4-03` (P0): Closed — deleted fabricated file AI helpers (`Review changes`/`Explain diff`/`Fix failing checks`) from `PullRequestFileScreenView`; restored exact RN 4-item AI helpers (`Explain this PR`, `Address feedback`, `Resolve conflicts`, `Watch PR`) and left-to-right `AI helpers` / primary / `Changed files` order.
- `P6G4-04` (P0): Closed — gated all draft-thread & prompted AI controls on `navigator.registry.canDraw(.thread(.draft(...)))` and existing linked-thread navigation on `canDraw(.thread(.existing(...)))`. Zero dead controls on trunk.
- `P6G4-05` (P1): S12 call sites closed (`loadPullRequestListStats` wired in `PullRequestsViewModel.hydrateMissingStats`, `loadPullRequestChecks` wired in `PullRequestDetailViewModel.refreshLiveChecks`). Production Rust FFI client bindings remain M3-INT / FFI (`#6485`); `UnconfiguredGoatCoreClient` intentionally fails closed per `ios-lane-rules.md`.
- `P6G4-06` (P1): Closed — extracted `PullRequestIdentityHeaderView` and rendered it above the `Overview / Guide / Activity` segmented control across all 3 tabs.
- `P6G4-07` (P1): Closed — capability/permission gating on `•••` menu items and Labels edit/add chip.
- `P6G4-08` (P1): Closed — AI helper disable conditions, `book`/`wrench.and.screwdriver`/`arrow.triangle.branch`/`eye` SF Symbols, and multi/settled/archived-thread submenu on `Continue thread`.
- `P6G4-09` (P1): Closed — stack-merge count label + auto-merge guard, expanded Checks `"Fix failing checks"`, conflicting Branch `"Resolve conflicts"`.
- `P6G4-10` (P1): Closed — atomic/persistent review draft storage (`goat.pr.reviewDrafts`) across `PullRequestCoordinatorStore` relaunch.
- `P6G4-11` (P1): Closed — `"Finish tour"` pops all `.pullRequestGuideStop` routes back to `.pullRequest`.
- `P6G4-12` (P1): Legacy `ThreadDetailView` modal PR sheet is already removed on merged trunk `e535fb231f` (via `#6524`); S12 exposes `PullRequestLinkParser.route(fromURL:environmentId:projectId:threadId:)` and names the 1-line hooks for Thread Chrome and Threads lanes without editing their files.
- `P6G4-13` (P2): Closed — base and head branches are separate tap-to-copy buttons in `PullRequestIdentityHeaderView`.
- `P6G4-14` (P2): Open / documented under Native Look Deviations in PR #6574 (inline `GoatSearchField` vs `.searchable` toolbar slot).
- `P6G4-15` (P2): Open on Xcode Mac — opt-in `S12PullRequestsSnapshotTests` generates 24 Light/Dark PNGs via `GOAT_SNAPSHOT_DIR`.

## Independent Code Review (`codex / gpt-6.1-terra`, `xhigh`)

- **Round 1 (`567c57fb64`):** Fixed P1 file/line anchor scrolling + focus + jump consumption, P1 gating prompted AI helpers on `canDrawDraftThread` (never dropping prompts on existing threads until `#6567` composer draft injection lands), P2 `loadGeneration`/`checksGeneration` guards and merging fresh checks into latest `detail`, and trailing EOF blank lines.
- **Round 2 (`dd016ce86c`):** Extracted `PullRequestDiffTargetSeeker` (unbounded page seeking with cycle guard, preserving pending targets across transient errors and concurrent pagination, resolving scroll anchors only once loaded, showing not-found banner when exhausted) with 4 behavioral async tests in `S12PullRequestsTests`.

## Pass-7 Audit Closure (`P7C-06..08`, `P6G4-03`, `P7T1b-08`, trunk `362978e101`)

- Merged latest `origin/goat2_native_ios_trunk` (`362978e101`).
- `P6G4-03` / `P7C-06` (P1): Updated AI helper titles & Work CTA in `PullRequestDetailView` and `PullRequestFileScreenView` to use `entry.shortLabel` (`Explain this \(shortLabel)`, `Watch \(shortLabel)`, `Work on \(shortLabel)`), `capabilities.canWatch`, and offline gating on `PullRequestFileScreenView`. Note: RN's toolbar wrench menu intentionally excludes `"Ask a question"` (`PullRequestControls.tsx:130`: `agent.actions.filter((action) => action.task !== "ask")`) because `"ask"` is the primary `Work on {shortLabel}` / `Continue thread` button; existing-thread AI prompt submenus remain gated on `canDrawDraftThread` until `#6567` (`ComposerDraftStore`) supports existing-thread prompt injection (per Terra R1 P1).
- `P7C-07` (P1): Allowed `Submit review` on `.draft` PRs when `reviewPermissions.verdicts` is non-empty (`PullRequestDetailView.swift:40-44`, matching `PullRequestRouteScreen.tsx:524`), and gated `Delete branch` on `!isOpen` instead of `entry.state != .open` (`:313`).
- `P7C-08` (P1): Added `PullRequestStackMergeEvaluator`, `.mergeStack(stackNumber:method:expectedHeads:)`, `PullRequestCapabilities.supportsStackActions`, `PullRequestStackRecord.number`/`isFresh`, `PullRequestStackLayer.headSha`, and RN stack-merge confirmation copy & lower-layer guards (`PullRequestMergeControls.tsx:66-179`, `pullRequestStack.ts:4-25,80-85`).
- `P7T1b-08` (P2) & S10 `#6596` `View PR` hook: Listed `Features/Workspace/WorkspacePullRequestSheets.swift` deletion as a Shell-lane hook (and S10's `ReviewLegacyDiffViewerBridge.swift`), and preserved RN `useOpenPullRequest.ts:26-42` params on `.pullRequest` + `PullRequestLinkParser.route(fromURL:...)` for S10's `View PR` hook.

## Entry-Point Hooks for Other Lanes (Not Edited Here)

1. **Account menu Pull requests row (Shell lane — `Features/Workspace/WorkspaceAccountMenu.swift:56,74-78,147-148`):** Already wired via `navigator.canOpen(.pullRequests)` -> `navigator.navigate(.pullRequests)`. Appears automatically once `.pullRequests` registers.
2. **Thread header PR control (Thread chrome lane — `Features/Workspace/ThreadChromeDestinations+Navigator.swift`):** Wire `openChangeRequest`:
   `openChangeRequest: navigator.canOpen(.pullRequest) ? { url in guard let route = PullRequestLinkParser.route(fromURL: url, environmentId: ref.environmentId, projectId: "", threadId: ref.threadId) else { return false }; return navigator.navigate(route) } : nil`
3. **Thread rows PR badge (Threads lane — `Features/Threads/ThreadsDestinations.swift` + `ThreadRowView.swift`):** Add `openPullRequests: (@MainActor (ThreadSummary) -> Void)?` gated on `navigator.canOpen(.pullRequest)` / `navigator.canOpen(.threadPullRequests)` routing single PR to `.pullRequest(...)` and stacked/multiple PRs to `.threadPullRequests(ref)`.

## Follow-up PR (`goat2_nt_ios_s12_pr_followup`, cut from `49640fb07a`)

- **Preview demo data (no live calls):**
  - `thr-keychain` (`mac-studio`): seeded branch `goat2_nt_ios_s12_pull_requests` with open PR `#6528` (`https://github.com/goat-si/goat/pull/6528`) in `PreviewReviewAndGitBacking`, `PreviewGoatCoreClient+ThreadChrome`, and `PreviewPullRequestV2Backing.threadLinksByThread`, plus a ready 2-open-layer stack (`#6524`, `#6528`) so Git sheet shows `View PR` and PR detail exercises stacked Merge (`Squash stack (2)`).
  - `thr-ci-nightly` (`cc-linux-01`): seeded branch `feat/cellular-backoff` with draft stacked PR `#6540` (`https://github.com/goat-si/pen/pull/6540`, stack layer 2 of 2 atop `#6538`) across Git status, Thread Chrome, and thread PR links.
  - Added `PreviewPullRequestV2Backing.canonicalKey(for:)` so PR URL navigation with empty `projectId` (`useOpenPullRequest.ts:26-42` / `PullRequestLinkParser.route(fromURL:)`) resolves detail, stack, guide, diff, and mutations cleanly.
- **`P6G4-14` closed:** Replaced inline `GoatSearchField` with native `.searchable(...)` across `PullRequestsView`, `PullRequestReviewersView`, `PullRequestLabelsView`, and `PullRequestFilterSearchView`.
- **`P6G4-15` & `P8B2-04` closed:** Added Light & Dark headless renders for `s12-pr-draft-stack-overview` plus the 4 remaining PR routes (`PullRequestReviewers`, `PullRequestLabels`, `PullRequestInlineComment`, `PullRequestEdit`) in `S12PullRequestsSnapshotTests` (34 Light & Dark 2x PNGs covering all 13 PR routes).
- **`P8B2-01` (P1) closed:** Treated `.open || .draft` as open across Overview checks/reviewers/branch rows (`PullRequestOverviewContentView`), `PullRequestReviewersView`, `PullRequestDetailViewModel.loadAll()` live checks refresh, and `PullRequestStackMergeEvaluator` so draft stack layers report `"Mark every layer being merged ready for review."` instead of `"Reopen the closed layers"`.
- **`P8B2-02` (P1) closed:** Disabled the Overview primary Merge button when `detail.autoMergeMethod != nil`, surfaced `"Reconnect to merge"` when disconnected, and added `"Retry stack lookup"` backed by `PullRequestDetailViewModel.reloadStack()` when `stackLoadError != nil && capabilities.supportsStackActions`.
- **`P8B2-03` (P2) closed:** Added RN's expanded Stack card footer (`"Base: <base>. Open a layer to review it or merge the stack through that layer."`) and replaced remaining hardcoded `"pull request"` labels/prompts with `entry.changeRequestSingular` across `PullRequestOverviewContentView`, `PullRequestDetailView`, and `PullRequestFileScreenView`.
- **Tests:** Added `S12PullRequestsPass8Tests` covering `P8B2-01..03`, `reloadStack()` recovery from a failing stack lookup, and persisted URL-target label round-trip reads.

## Device Follow-up (`goat2_nt_ios_s12_pr_number_formatting`, cut from `957c5033315`)

- **P1 (PR/line numbers formatted with thousands separators):**
  - Root cause: PR screens passed string literals interpolating `Int` directly into SwiftUI `LocalizedStringKey` initializers (`.navigationTitle("#\(viewModel.target.number)")`, `Text("#\(target.number) · \(target.repository)")`, `Text("#\(entry.number)")`, etc.), which invokes `NumberFormatter` grouping (`#6,599`, `#6,528 · goat-si/goat`). By contrast, the thread row PR badge (`ThreadPullRequestBadge.swift` -> `ThreadRowView.swift:244` `Text(badge.label)`) and Git sheet rows (`GitOverviewLinkedPullRequestsSection.swift:102` `Text("#\(String(link.number))")`, `ThreadGitActionsLogic.swift:270,526`) pass plain `String` values, bypassing `LocalizedStringKey`.
  - Fix: Added `PullRequestNumberFormatting` (`numberTag`, `targetSubtitle`, `stackLayerTitle`, `lineRange`, `lineLocation` returning plain `String`) and updated all 12 `LocalizedStringKey` sites across `PullRequestDetailView`, `PullRequestEditView`, `PullRequestLabelsView`, `PullRequestReviewersView`, `PullRequestOverviewContentView`, `PullRequestsComponents`, `ThreadPullRequestsSheetView`, `PullRequestGuideView`, and `PRInlineReviewView`.
- **P2 (Demo Git created PR `#6599` not in PR V2 Preview backing):**
  - Coordinated read-only with `PreviewGoatCoreClient+ReviewAndGit.swift:308-332` (`.createPR` / `.commitPushPR` report `#6599`, `https://github.com/goat-si/goat/pull/6599`) without editing that file.
  - Added `PreviewPullRequestV2Backing+DemoGitPR.swift` and wired `ensureDemoGitCreatedPullRequest(for:reviewAndGit:)` into `PreviewGoatCoreClient+PullRequestsV2.swift`, returning a live-shape `#6599` detail/activity/diff/threads record derived from `reviewAndGit.statusByThread` (while unknown PR numbers like `#9999` still fail with not found).
- **Tests:** Added `S12PullRequestNumberAndDemoGitTests` covering plain-string builders for numbers > 999, a source-level guard against `LocalizedStringKey` `#\(` / line-number `Int` interpolation across `Features/PullRequests` and `Features/ReviewAndDecisions`, and end-to-end Preview `.createPR` -> `PullRequestLinkParser.route` -> `loadPullRequestDetailV2` / `PullRequestDetailViewModel.loadAll()`.

## Pass-14 & Pass-10 Parity Rows (`goat2_nt_ios_s12_pass14_rows`, cut from `217bd23bea`)

- **`P14C-05`:** Added `Section(PullRequestNumberFormatting.targetSubtitle(number:repository:))` context-menu titles to `PullRequestsComponents.swift` and `ThreadPullRequestsSheetView.swift` matching RN `PullRequestListRow.tsx:68` and `LinkedPullRequestList.tsx:171` (`<Menu title="#number · repository">`), while keeping RN's row-header order `{repository} #{number}` (`PullRequestListRow.tsx:113`, `LinkedPullRequestList.tsx:116-119`).
- **`P14C-06`:** Updated Stack card rows in `PullRequestOverviewContentView.swift` to show `layer.title ?? layer.headBranch` as the title and `#number · i of n` as the detail (`PullRequestNumberFormatting.stackLayerPrimaryTitle` / `stackLayerDetail`, matching RN `PullRequestStackCard.tsx:68-73`).
- **`P14C-07`:** Updated `PRReviewRules.reviewSubtitle(number:headSHA:repository:)` in `PRReviewModels.swift` and its call sites (`PullRequestReviewRouteScreens.swift`, `PRInlineReviewSubmitSheet.swift`) to fall back to `#number · repository` when `headSHA` is missing (matching RN `PullRequestReviewSheet.tsx:148`).
- **`P10O1-05`:** Added `PullRequestMergeButtonPresentation.resolve(...)` and updated `PullRequestOverviewContentView.mergeSplitRow` so conflicting PRs display `"Resolve conflicts to merge"` with `"exclamationmark.triangle.fill"` instead of disabled `"Merge (<method>)"` (matching RN `pullRequestActions.ts:146-147`).
- **Tests:** Added `S12PullRequestsPass14Tests` covering all four rows (`P14C-05`, `P14C-06`, `P14C-07`, `P10O1-05`).

## Pass-15 Parity Rows (`goat2_nt_ios_s12_pass15_rows`, cut from `352c969333`)

- **`P15B-04`:** Added `PullRequestNumberFormatting.stackLayerStatusLabel(state:isDraft:)` (`Open`, `Draft`, `Merged`, `Closed`) and displayed it beside the chevron for non-current layers in the expanded Stack card (`PullRequestOverviewContentView.swift`, matching RN `PullRequestStackCard.tsx:72`).
- **`P15B-05`:** Changed conflicting merge button glyph in `PullRequestMergeButtonPresentation.resolve(...)` from filled `exclamationmark.triangle.fill` to outline `exclamationmark.triangle` (matching RN `pullRequestGlyphs.ts:9` / `pullRequestActions.ts:143`).
- **Tests:** Extended `S12PullRequestsPass14Tests` with `testStackLayerStatusLabelCoversAllStates` and updated the conflict icon assertion to `exclamationmark.triangle`.

## Stack Card VoiceOver Accessibility (`goat2_nt_ios_s12_stack_a11y`, cut from `26f8577072`)

- **P2 VoiceOver fix:** Added `.accessibilityHidden(true)` directly to the `Image(systemName:)` elements inside `PullRequestStatusGlyphView` (`PullRequestsSharedComponents.swift`) and decorative Stack card SF Symbols (`square.stack.3d.up`, `chevron.up`/`chevron.down`, `chevron.right` in `PullRequestOverviewContentView.swift`) so SwiftUI buttons never announce raw SF Symbol names such as `"Triangular Arrow With A Pull Gesture"`.
- Added combined VoiceOver label builders `PullRequestNumberFormatting.stackHeaderAccessibilityLabel(position:total:isFresh:)` and `stackLayerAccessibilityLabel(...)` matching RN `PullRequestStackCard.tsx:46-72`, wired onto both the Stack header and expanded layer row buttons.
- **Tests:** Extended `S12PullRequestsPass14Tests` with `testStackCardAccessibilityLabelsExcludeDecorativeIconNames`.

## PR Routing Trust Revocation, Native PR Routing Client & Pass-18 Accessibility (`goat2_nt_ios_s12_pr_routing`, cut from `37070b75aa`)

- **Trust revocation (`PullRequestRoutingStore.swift:90`, `SettingsMachineDetailViewModel.swift:112`):**
  - Added `DevicePullRequestRoutingStore(defaults:loadedMachines:)` distinguishing an unloaded workspace (`nil`, revokes nothing) from a loaded empty list (`[]`, last environment removed -> revokes all stored trust), plus `DevicePullRequestRoutingStore.forget(environmentID:defaults:)` and `routingSnapshot()`.
  - Updated `GoatAppDestinations.connectionsModel` (`loadedMachines: { workspace?.snapshot?.machines }`), `ConnectionsSheetModel.refreshRouting()` (reconciles when `phase == .loaded` even if `records.isEmpty`), `SettingsMachineDetailViewModel.confirmRemove()` + `SettingsPageRegistry.machineDetailBuilder` (forgets trust immediately on removal so remove + re-pair between loads starts `.off`), and `PairingViewModel.completeHubPairing` hub-replacement removal.
- **Native PR routing (`PullRequestRoutingClient.swift`, `PullRequestRoutingClient+Operations.swift`):**
  - Wired `PullRequestCoordinatorStore` and `PullRequestsDestinations.register(...)` to wrap `workspace.client` with `PullRequestRoutingClient`, reading `DevicePullRequestRoutingStore` (`routingSnapshot()`) for every RN-routable PR read and write (`packages/client-runtime/src/state/pullRequestRouting.ts`), enforcing `.read`/`.readWrite` permissions, verified account identity (`PullRequestRoutingVerifying`, fail-closed when unverified/mismatched), local-first candidate ordering, pre-dispatch-only write failover, origin project/environment normalization, routed state reporting, and reader invalidation while keeping review guides and `goat2-remote:` threads unrouted.
  - Conformed `PreviewGoatCoreClient` to `PullRequestRoutingVerifying` (enforcing `expectedAccountId` on all routed PR reads/mutations) and forwarded `PullRequestRoutingVerifying` + `supportsPullRequestRoutingVerification` through `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient`.
  - Gated `PullRequestRoutingSwitch.showsSection(for:)` on `supportsPullRequestRoutingVerification == true` (`showsSection == false` default): mounts on Preview/Demo where PR V2 and verified routing are backed end-to-end, while staying honestly unmounted on live clients until M3-INT attaches wire-compatible live PR V2 and host identity RPCs (and automatically mounts once `LiveGoatCoreClient` conforms).
  - Hardened `PullRequestRoutingClient` with `expectedAccountId` propagation on every routed & guarded dispatch, strict pre-dispatch-only write failover (excluding `.environmentOffline`), `CancellationError` propagation without fallback dispatch, and non-cooperative `TimeoutRaceState` timeouts (2s probe, 30s read, 5s state report).
- **Pass-18 Stack card VoiceOver rows (`P18C-04`, `P18C-05`):**
  - `P18C-04`: Added `PullRequestNumberFormatting.stackHeaderAccessibilityValue(isExpanded:)` (`"Expanded"` / `"Collapsed"`) and attached `.accessibilityValue(...)` to the Stack card header button (`PullRequestOverviewContentView.swift`).
  - `P18C-05`: Rendered the current Stack layer as a non-button row (`row.accessibilityElement(children: .ignore).accessibilityLabel(label)`) instead of a `.disabled(layer.isCurrent)` `Button`, so VoiceOver announces it as the current layer rather than a dimmed button.
- **Tests:** Extended `PullRequestRoutingStoreTests`, added `S12PullRequestRoutingTests`, and extended `S12PullRequestsPass14Tests` for `P18C-04` and `P18C-05`.

## Cutover Pre-Startup Guard on `supportsPullRequestRoutingVerification` (`goat2_nt_ios_s12_cutover_sync_guard`, cut from `a128c5df33`)

- Guarded `CutoverGatedGoatCoreClient.supportsPullRequestRoutingVerification` with `cutoverGate.allowsClientStartupSync ? ... : false` (matching #6766's rule across all sync capability getters).
- Extended `CutoverGatePreCutoverSafetyTests` (including a `PreviewGoatCoreClient`-backed gated wrapper proving the wrapper itself returns `false` pre-cutover regardless of underlying client) and updated `S12PullRequestRoutingTests.testProductionWrappersStayFailClosedUntilLiveClientConforms` to assert both pre-cutover `false` and post-cutover forwarding.

## Verification & `NOT RUN:`

- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- `git diff --check origin/goat2_native_ios_trunk -- apps/mobile-ios`: clean.
- Static `NativeDesignGateTests` regex scan across all Swift sources: 0 violations; every S12-owned file <= 600 lines.
- `NOT RUN:` Local `swift build` / `swift test` (CLT-only Mac; `swift-package` dyld crash in `BuildServerProtocol.framework` — verified via hosted `Native iOS build and tests` workflow on Xcode 27.2).
- `NOT RUN:` iOS Simulator / Phone Use / `GOAT_SNAPSHOT_DIR` PNG upload (requires Xcode Mac; render command provided in PR #6635 and READY report).
