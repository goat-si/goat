import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Lane S12 Pull Requests parity tests: route registration (13 RN routes), account menu entry point,
/// per-environment filter persistence (U5-25), saved views, query/activity/file rules, word wrap (U5-30),
/// detail tab reset (U5-26), thread linked PRs, and anti-fabrication checks (TICKET-19, U5-23..U5-29).
@MainActor
final class S12PullRequestsTests: XCTestCase {
    private let sampleTarget = GoatPullRequestTarget(
        environmentId: "mac-studio",
        projectId: "proj-goat",
        repository: "goat-si/goat",
        number: 6528
    )

    // MARK: - Route Registration & Account Menu Entry Point

    func testAllThirteenPullRequestRoutesRegisterAndDrawThroughAppDestinations() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        let navigator = workspace.navigator
        XCTAssertFalse(workspace.accountMenuItems.contains(.pullRequests), "Hidden before registration")

        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        XCTAssertEqual(PullRequestsDestinations.allRouteNames.count, 13)
        for name in PullRequestsDestinations.allRouteNames {
            XCTAssertTrue(navigator.canOpen(name), "\(name.rawValue) must be registered")
        }

        // Account menu Pull requests row appears automatically and pushes PullRequests as a card.
        XCTAssertTrue(workspace.accountMenuItems.contains(.pullRequests))
        workspace.selectAccountMenuItem(.pullRequests)
        XCTAssertEqual(navigator.path, [.pullRequests])
        XCTAssertTrue(navigator.presentations.isEmpty, "PullRequests pushes as a card (U5-23)")

        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        let routes: [GoatRoute] = [
            .pullRequests,
            .threadPullRequests(ref),
            .pullRequest(environmentId: "mac-studio", projectId: "proj-goat", repository: "goat-si/goat", number: 6528),
            .pullRequestGuideStop(GoatPullRequestGuideStopParams(target: sampleTarget, position: 0, guideHeadSha: "4f1c2a9", guideGeneratedAt: "2026-12-19T02:00:00Z")),
            .pullRequestFile(GoatPullRequestFileParams(target: sampleTarget, path: "apps/mobile-ios/README.md")),
            .pullRequestFiles(GoatPullRequestDiffParams(target: sampleTarget)),
            .pullRequestReviewers(sampleTarget),
            .pullRequestLabels(sampleTarget),
            .pullRequestFilterSearch(GoatPullRequestFilterSearchParams(kind: .labels, environmentIds: ["mac-studio"], suggestions: ["ios"])),
            .pullRequestDiscussion(GoatPullRequestDiscussionParams(target: sampleTarget, discussionId: "thread-1")),
            .pullRequestInlineComment(GoatPullRequestInlineCommentParams(
                target: sampleTarget, path: "apps/mobile-ios/README.md", side: "right",
                oldLine: nil, newLine: 13, positionKind: "added", headSha: "4f1c2a9", code: "line"
            )),
            .pullRequestReview(GoatPullRequestReviewParams(target: sampleTarget, mode: .comment)),
            .pullRequestEdit(GoatPullRequestEditParams(target: sampleTarget, field: .title)),
        ]
        for route in routes {
            XCTAssertNotNil(navigator.registry.view(for: route), "Route \(route.name.rawValue) must draw")
        }
    }

    // MARK: - Per-Environment Filter Persistence & Saved Views (U5-25)

    func testFiltersPersistPerEnvironmentAcrossRelaunch() {
        let storage = MemoryPullRequestStorage()
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let store1 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)

        store1.selectEnvironment("mac-studio")
        store1.updateControls { $0.state = .closed; $0.involvement = .authored }
        store1.selectEnvironment("cc-linux-01")
        store1.updateControls { $0.state = .merged; $0.filters.checks = .failing }

        let store2 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        XCTAssertEqual(store2.selectedEnvironmentId, "cc-linux-01")
        XCTAssertEqual(store2.activeControls.state, .merged)
        XCTAssertEqual(store2.activeControls.filters.checks, .failing)

        store2.selectEnvironment("mac-studio")
        XCTAssertEqual(store2.activeControls.state, .closed)
        XCTAssertEqual(store2.activeControls.involvement, .authored)
    }

    func testSavedViewsCRUDLimitAndUnreadableRecovery() {
        let storage = MemoryPullRequestStorage()
        storage.saveData(Data("not-json-array".utf8), forKey: "goat.pr.pullRequestSavedViews")
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let unreadableStore = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        XCTAssertEqual(unreadableStore.savedViewsStatus, .unreadable)
        XCTAssertFalse(unreadableStore.canAddSavedView)

        unreadableStore.clearUnreadableSavedViews()
        XCTAssertEqual(unreadableStore.savedViewsStatus, .ok)
        XCTAssertTrue(unreadableStore.canAddSavedView)

        let created = unreadableStore.createSavedView(
            name: "PRs Requesting My Review",
            environmentId: "mac-studio",
            controls: PullRequestListControls(state: .open, involvement: .reviewing),
            query: "label:ios"
        )
        XCTAssertNotNil(created)
        XCTAssertNil(unreadableStore.createSavedView(
            name: "prs requesting my review",
            environmentId: nil,
            controls: .defaultControls,
            query: ""
        ), "Duplicate case-insensitive view name must be rejected")

        if let id = created?.id {
            XCTAssertTrue(unreadableStore.renameSavedView(id: id, to: "My iOS Reviews"))
            XCTAssertEqual(unreadableStore.savedViews.first?.name, "My iOS Reviews")
            unreadableStore.deleteSavedView(id: id)
            XCTAssertTrue(unreadableStore.savedViews.isEmpty)
        }
    }

    // MARK: - Word Wrap Persisted via Appearance `codeWordBreak` (U5-30)

    func testWordWrapTogglesAndPersistsSettingsCodeWordBreak() {
        let prefStorage = MemoryPreferenceStorage()
        let settings1 = SettingsPreferences(storage: prefStorage)
        let prPrefs1 = PullRequestPreferencesStore(storage: MemoryPullRequestStorage(), settingsPreferences: settings1)

        XCTAssertFalse(prPrefs1.codeWordBreak)
        prPrefs1.toggleCodeWordBreak()
        XCTAssertTrue(prPrefs1.codeWordBreak)
        XCTAssertTrue(settings1.document.resolvedCodeWordBreak)

        let settings2 = SettingsPreferences(storage: prefStorage)
        let prPrefs2 = PullRequestPreferencesStore(storage: MemoryPullRequestStorage(), settingsPreferences: settings2)
        XCTAssertTrue(prPrefs2.codeWordBreak, "Word wrap must survive relaunch via Appearance codeWordBreak")
    }

    // MARK: - Query, File & Activity Filter Rules

    func testQueryParserFileClassifierDirectoryGroupingAndActivityFilter() {
        let parsed = PullRequestFilterRules.parseQuery("label:ios -label:wip author:@me draft:false review:approved checks:passing fix")
        XCTAssertEqual(parsed.labels, ["ios"])
        XCTAssertEqual(parsed.excludedLabels, ["wip"])
        XCTAssertEqual(parsed.author, "me")
        XCTAssertEqual(parsed.draft, .hide)
        XCTAssertEqual(parsed.review, .approved)
        XCTAssertEqual(parsed.checks, .passing)
        XCTAssertEqual(parsed.freeText, "fix")

        XCTAssertTrue(PullRequestFilterRules.isTestOrMockFile("apps/mobile-ios/Tests/GoatMobileiOSTests/FooTests.swift"))
        XCTAssertTrue(PullRequestFilterRules.isTestOrMockFile("src/__mocks__/client.ts"))
        XCTAssertFalse(PullRequestFilterRules.isTestOrMockFile("apps/mobile-ios/Sources/Features/PRs/PullRequestsView.swift"))

        let choices = PullRequestFilterRules.filterChoices(selected: ["ios"], loaded: ["ios", "parity", "bug"], hosted: ["docs", "bug"], query: "")
        XCTAssertEqual(choices, ["ios", "parity", "bug", "docs"])

        let activity = PullRequestActivityRecord(
            comments: [
                PullRequestActivityComment(id: "bot-1", author: PullRequestActor(login: "bot", isBot: true), body: "CI", createdAtMs: 10),
                PullRequestActivityComment(id: "human-1", author: PullRequestActor(login: "jun"), body: "LGTM", createdAtMs: 20),
            ],
            discussions: [
                PullRequestActivityThread(
                    id: "d-1",
                    thread: ReviewThread(id: "d-1", path: "a.swift", line: 1, isResolved: true, comments: [ReviewThreadComment(id: "c1", authorLogin: "mina", body: "Done", createdAtMs: 15)]),
                    createdAtMs: 15
                ),
            ],
            commits: [PullRequestActivityCommit(oid: "abc1234", messageHeadline: "Initial", committedAtMs: 5)]
        )
        let defaultResult = PullRequestActivityFilterRules.rows(from: activity, kind: .all, visibility: PullRequestActivityVisibility(), newestFirst: true)
        XCTAssertEqual(defaultResult.hiddenCount, 2, "Bot comments and resolved discussions hidden by default")
        XCTAssertEqual(defaultResult.rows.map(\.id), ["comment:human-1", "commit:abc1234"])

        let showAll = PullRequestActivityFilterRules.rows(from: activity, kind: .all, visibility: PullRequestActivityVisibility(bots: true, resolved: true), newestFirst: false)
        XCTAssertEqual(showAll.hiddenCount, 0)
        XCTAssertEqual(showAll.rows.map(\.id), ["commit:abc1234", "comment:bot-1", "discussion:d-1", "comment:human-1"])
    }

    // MARK: - Detail Tab Reset & Actions (U5-26, U5-27)

    func testDetailTabDefaultsToOverviewAndResetsAcrossInstances() async {
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs)

        let vm1 = PullRequestDetailViewModel(target: sampleTarget, coordinator: coordinator)
        await vm1.loadAll()
        XCTAssertEqual(vm1.selectedTab, .overview)
        XCTAssertEqual(vm1.availableTabs, [.overview, .guide, .activity])
        vm1.selectedTab = .activity

        let vm2 = PullRequestDetailViewModel(target: sampleTarget, coordinator: coordinator)
        XCTAssertEqual(vm2.selectedTab, .overview, "Leaving and re-entering PR resets to Overview (U5-26)")

        let timelineTarget = GoatPullRequestTarget(
            environmentId: "mac-studio", projectId: "proj-goat", repository: "goat-si/goat", number: 6528,
            navigationUrl: "https://github.com/goat-si/goat/pull/6528#timeline"
        )
        let vmTimeline = PullRequestDetailViewModel(target: timelineTarget, coordinator: coordinator)
        XCTAssertEqual(vmTimeline.selectedTab, .activity)
    }

    // MARK: - Thread Linked Pull Requests & Mention Detector

    func testThreadLinkedPullRequestsLinkWatchAndUnlink() async throws {
        let client = PreviewGoatCoreClient()
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        let initial = try await client.loadThreadLinkedPullRequests(thread: ref)
        XCTAssertEqual(initial.count, 2)

        let linked = try await client.linkThreadPullRequest(thread: ref, input: "#6555")
        XCTAssertEqual(linked.count, 3)

        let watched = try await client.setThreadPullRequestWatch(thread: ref, pullRequestURL: linked[2].url, watching: true)
        XCTAssertEqual(watched.first(where: { $0.url == linked[2].url })?.isWatching, true)

        let unlinked = try await client.unlinkThreadPullRequest(thread: ref, pullRequestURL: linked[2].url)
        XCTAssertEqual(unlinked.count, 2)

        let token = try XCTUnwrap(PullRequestMentionDetector.detect(in: "cc @mi", allowMentions: true, referenceSigils: ["#"]))
        XCTAssertEqual(token.sigil, "@")
        XCTAssertEqual(token.query, "mi")
        let applied = PullRequestMentionDetector.apply(
            item: PullRequestFilterOptionItem(value: "mina", label: "mina"),
            to: "cc @mi",
            token: token
        )
        XCTAssertEqual(applied, "cc @mina ")

        let ghRoute = PullRequestLinkParser.route(
            fromURL: "https://github.com/goat-si/goat/pull/6574#timeline",
            environmentId: "mac-studio",
            projectId: "proj-goat",
            threadId: "thr-1"
        )
        XCTAssertEqual(
            ghRoute,
            .pullRequest(
                environmentId: "mac-studio",
                projectId: "proj-goat",
                repository: "goat-si/goat",
                number: 6574,
                host: "github.com",
                threadId: "thr-1",
                navigationUrl: "https://github.com/goat-si/goat/pull/6574#timeline"
            )
        )
        let glRoute = PullRequestLinkParser.route(
            fromURL: "https://gitlab.com/team/sub/repo/-/merge_requests/99",
            environmentId: "mac-studio",
            projectId: "proj-gl"
        )
        XCTAssertEqual(
            glRoute,
            .pullRequest(
                environmentId: "mac-studio",
                projectId: "proj-gl",
                repository: "team/sub/repo",
                number: 99,
                host: "gitlab.com",
                threadId: nil,
                navigationUrl: "https://gitlab.com/team/sub/repo/-/merge_requests/99"
            )
        )
    }

    // MARK: - Anti-Fabrication & Pass-6 Parity Guards (TICKET-19, U5-23..U5-29, P6G4-01..13)

    func testReviewDraftsPersistAcrossCoordinatorRelaunch() {
        let storage = MemoryPullRequestStorage()
        let settings = SettingsPreferences(storage: MemoryPreferenceStorage())
        let prefs1 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord1 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs1)

        let inline = PendingReviewComment(
            id: "draft-1",
            path: "apps/mobile-ios/README.md",
            oldPath: nil,
            position: .added(newLine: 42),
            headSHA: "abc1234",
            code: "+let x = 1",
            body: "Add unit test"
        )
        coord1.updateDraft(for: sampleTarget) { draft in
            draft.summary = "Looks solid overall"
            draft.comment = "Follow-up note"
            draft.comments = [inline]
            draft.replacingDraftID = "draft-1"
        }

        let prefs2 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord2 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs2)
        let restored = coord2.draft(for: sampleTarget)
        XCTAssertEqual(restored.summary, "Looks solid overall")
        XCTAssertEqual(restored.comment, "Follow-up note")
        XCTAssertEqual(restored.comments, [inline])
        XCTAssertEqual(restored.replacingDraftID, "draft-1")

        coord2.updateDraft(for: sampleTarget) { $0 = PullRequestReviewDraftState() }
        let prefs3 = PullRequestPreferencesStore(storage: storage, settingsPreferences: settings)
        let coord3 = PullRequestCoordinatorStore(client: PreviewGoatCoreClient(), preferences: prefs3)
        XCTAssertTrue(coord3.draft(for: sampleTarget).isEmpty)
    }

    func testThreadDrawabilityAndChooserRulesPreventDeadDraftControls() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)

        // S8c registers the New thread draft, so Work on PR and the AI helpers that open a draft are reachable.
        XCTAssertTrue(
            PullRequestThreadNavigationHelper.canDrawDraft(navigator: workspace.navigator),
            "Work on PR / AI helpers gate on canDraw(.thread(.draft)), which S8c registers"
        )
        XCTAssertTrue(
            PullRequestThreadNavigationHelper.canDrawExisting(
                id: "thr-1",
                environmentId: "mac-studio",
                fallbackEnvironmentId: "mac-studio",
                navigator: workspace.navigator
            )
        )

        let active = PullRequestLinkedThread(id: "t1", environmentId: "mac-studio", title: "Active")
        let settled = PullRequestLinkedThread(id: "t2", environmentId: "mac-studio", title: "Settled", isSettled: true)
        XCTAssertEqual(PullRequestThreadNavigationHelper.singleDefaultThread(from: [active]), active)
        XCTAssertFalse(PullRequestThreadNavigationHelper.shouldChooseThread(threads: [active]))
        XCTAssertNil(PullRequestThreadNavigationHelper.singleDefaultThread(from: [settled]))
        XCTAssertTrue(PullRequestThreadNavigationHelper.shouldChooseThread(threads: [settled]))
        XCTAssertTrue(PullRequestThreadNavigationHelper.shouldChooseThread(threads: [active, settled]))
    }

    func testPullRequestsFeatureShipsZeroWatchBellDoneButtonOrInlineApproveButtons() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/PRs")
        let listSource = try String(contentsOf: root.appendingPathComponent("PullRequestsView.swift"), encoding: .utf8)
        let componentsSource = try String(contentsOf: root.appendingPathComponent("PullRequestsComponents.swift"), encoding: .utf8)
        let detailSource = try String(contentsOf: root.appendingPathComponent("PullRequestDetailView.swift"), encoding: .utf8)
        let overviewSource = try String(contentsOf: root.appendingPathComponent("PullRequestOverviewContentView.swift"), encoding: .utf8)
        let filesSheetSource = try String(contentsOf: root.appendingPathComponent("PullRequestFilesSheetView.swift"), encoding: .utf8)
        let fileScreenSource = try String(contentsOf: root.appendingPathComponent("PullRequestFileScreenView.swift"), encoding: .utf8)
        let reviewSource = try String(contentsOf: root.appendingPathComponent("PullRequestReviewRouteScreens.swift"), encoding: .utf8)
        let guideSource = try String(contentsOf: root.appendingPathComponent("PullRequestGuideView.swift"), encoding: .utf8)
        let identitySource = try String(contentsOf: root.appendingPathComponent("PullRequestIdentityHeaderView.swift"), encoding: .utf8)

        XCTAssertFalse(listSource.contains("Filter watched pull requests"), "Watch bell removed (U5-24)")
        XCTAssertFalse(listSource.contains("Button(\"Done\")"), "PullRequests is a pushed route without Done (U5-23)")
        XCTAssertFalse(listSource.contains("NavigationStack"), "PullRequests must not nest a NavigationStack")
        XCTAssertFalse(componentsSource.contains("PrDetailSheetView"), "Row pushes PullRequest, never a sheet (U5-23)")
        XCTAssertFalse(overviewSource.contains("Inspect Diff"), "Inspect Diff removed in favor of PullRequestFiles/PullRequestFile (U5-28)")
        XCTAssertFalse(overviewSource.contains("Request Changes"), "Inline Request Changes removed in favor of PullRequestReview sheet (U5-27)")

        // Pass-6 parity guards (P6G4-01, P6G4-02, P6G4-03, P6G4-06, P6G4-11, P6G4-13)
        XCTAssertFalse(detailSource.contains(".pullRequestFiles("), "Changed files toolbar button scrolls Overview instead of opening PullRequestFiles sheet (P6G4-01)")
        XCTAssertTrue(detailSource.contains("proxy.scrollTo(\"pr-overview-files\""), "Overview files scroll anchor present (P6G4-01)")
        XCTAssertTrue(filesSheetSource.contains("[.fraction(0.6), .large]"), "PullRequestFiles sheet supports full detent (P6G4-02)")
        XCTAssertTrue(reviewSource.contains("[.fraction(0.75), .large]"), "Review/InlineComment sheets support full detent (P6G4-02)")
        XCTAssertFalse(fileScreenSource.contains("\"Review changes\""), "Fabricated file AI helper deleted (P6G4-03)")
        XCTAssertFalse(fileScreenSource.contains("\"Explain diff\""), "Fabricated file AI helper deleted (P6G4-03)")
        XCTAssertTrue(detailSource.contains("PullRequestIdentityHeaderView(viewModel: viewModel)"), "Shared identity header renders above segmented tabs (P6G4-06)")
        XCTAssertTrue(guideSource.contains("while navigator?.path.last?.name == .pullRequestGuideStop"), "Finish tour pops all guide stops back to PR detail (P6G4-11)")
        XCTAssertTrue(identitySource.contains("copyLabel: .copyBaseBranch") && identitySource.contains("copyLabel: .copyHeadBranch"), "Base and head branches have separate copy buttons (P6G4-13)")
        XCTAssertTrue(fileScreenSource.contains("ScrollViewReader") && fileScreenSource.contains("PullRequestDiffTargetSeeker"), "File screen loads target pages and scrolls to file/line anchors")
        XCTAssertTrue(detailSource.contains("ForgeText.explainTerm.format(effectiveLocale, shortLabel)") && fileScreenSource.contains("Explain this \\(shortLabel)"), "AI helpers use provider shortLabel (P7C-06)")
        XCTAssertTrue(detailSource.contains("capabilities?.deleteBranch == true, !isOpen"), "Draft PRs never show Delete branch (P7C-07)")
    }

    func testStackMergeEvaluatorGuardsAndConfirmation() {
        let l1 = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: "sha1", state: .open, isDraft: false, position: 1, total: 2)
        let l2 = PullRequestStackLayer(projectId: "p", repository: "r", number: 11, headBranch: "b2", headSha: "sha2", state: .open, isDraft: false, position: 2, total: 2, isCurrent: true)
        let freshStack = PullRequestStackRecord(number: 10, baseBranch: "main", layers: [l1, l2], isFresh: true)

        let ready = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertNil(ready.blockedReason)
        XCTAssertEqual(ready.layers.map(\.number), [10, 11])
        XCTAssertEqual(ready.heads, [PullRequestStackExpectedHead(number: 10, headSha: "sha1"), PullRequestStackExpectedHead(number: 11, headSha: "sha2")])

        let unsupported = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: false, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(unsupported.blockedReason, "This environment can display stacks but cannot merge them.")

        let stale = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [l1, l2], isFresh: false), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(stale.blockedReason, "Refresh the stack before merging.")

        let failedRefresh = PullRequestStackMergeEvaluator.evaluate(stack: freshStack, number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: false, stackLoadError: "offline")
        XCTAssertEqual(failedRefresh.blockedReason, "Refresh the stack before merging.")

        let draftLower = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: "sha1", state: .open, isDraft: true, position: 1, total: 2)
        let draftEval = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [draftLower, l2], isFresh: true), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(draftEval.blockedReason, "Mark every layer being merged ready for review.")

        let missingSha = PullRequestStackLayer(projectId: "p", repository: "r", number: 10, headBranch: "b1", headSha: nil, state: .open, isDraft: false, position: 1, total: 2)
        let missingShaEval = PullRequestStackMergeEvaluator.evaluate(stack: PullRequestStackRecord(number: 10, baseBranch: "main", layers: [missingSha, l2], isFresh: true), number: 11, singular: "pull request", supportsStackActions: true, isStackLoaded: true, stackLoadError: nil)
        XCTAssertEqual(missingShaEval.blockedReason, "Refresh the stack to load its latest revisions before merging.")
    }

    func testFileFocusResolverAndJumpConsumption() {
        let lines = [
            DiffLineItem(kind: .context, oldLine: 10, newLine: 10, content: "let a = 1"),
            DiffLineItem(kind: .deletion, oldLine: 11, newLine: nil, content: "let b = 2"),
            DiffLineItem(kind: .addition, oldLine: nil, newLine: 11, content: "let b = 3"),
            DiffLineItem(kind: .addition, oldLine: nil, newLine: 12, content: "let c = 4"),
        ]
        XCTAssertEqual(
            PullRequestFileFocusResolver.lineIndex(in: lines, focus: GoatPullRequestDiffFocus(side: "left", start: 11, end: 11)),
            1
        )
        XCTAssertEqual(
            PullRequestFileFocusResolver.lineIndex(in: lines, focus: GoatPullRequestDiffFocus(side: "right", start: 12, end: 12)),
            3
        )
        XCTAssertEqual(PRInlineReviewDiffContent.fileAnchorID(for: "a.swift"), "pr-diff-file::a.swift")
        XCTAssertEqual(PRInlineReviewDiffContent.lineAnchorID(path: "a.swift", lineIndex: 3), "pr-diff-line::a.swift::3")

        let coord = PullRequestCoordinatorStore(
            client: PreviewGoatCoreClient(),
            preferences: PullRequestPreferencesStore(storage: MemoryPullRequestStorage(), settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage()))
        )
        coord.requestFileJump(for: sampleTarget, path: "a.swift", token: "tok-1")
        XCTAssertEqual(coord.fileJumpByKey[sampleTarget.storageKey]?.path, "a.swift")
        coord.consumeFileJump(for: sampleTarget, token: "wrong")
        XCTAssertNotNil(coord.fileJumpByKey[sampleTarget.storageKey])
        coord.consumeFileJump(for: sampleTarget, token: "tok-1")
        XCTAssertNil(coord.fileJumpByKey[sampleTarget.storageKey])
    }

    func testDiffTargetSeekerHandlesDeepPaginationTransientErrorConcurrentLoadAndMissingFile() async {
        func makeFile(_ name: String, line: Int = 10) -> DiffFileDetail {
            DiffFileDetail(
                summary: DiffFileSummaryItem(path: name, status: .modified, additions: 1, deletions: 0),
                hunks: [DiffHunkItem(header: "@@ -1,1 +1,1 @@", oldStart: 1, oldCount: 1, newStart: 1, newCount: 1, lines: [DiffLineItem(kind: .addition, oldLine: nil, newLine: line, content: "+x")])]
            )
        }
        // 1) Target on page 12 (> 8 pages) with focus resolves exact line anchor.
        let seeker = PullRequestDiffTargetSeeker()
        seeker.reset(with: PullRequestDiffPage(headSha: "sha", files: [makeFile("f0.swift")], nextCursor: "p1"))
        let deepResolved = await seeker.seekTarget(path: "f12.swift", focus: GoatPullRequestDiffFocus(side: "right", start: 42, end: 42)) { cursor in
            let idx = Int(cursor.dropFirst())!
            return PullRequestDiffPage(
                headSha: "sha",
                files: [makeFile("f\(idx).swift", line: idx == 12 ? 42 : 10)],
                nextCursor: idx < 12 ? "p\(idx + 1)" : nil
            )
        }
        XCTAssertEqual(deepResolved?.path, "f12.swift")
        XCTAssertEqual(deepResolved?.lineIndex, 0)
        XCTAssertEqual(deepResolved?.anchorID, PRInlineReviewDiffContent.lineAnchorID(path: "f12.swift", lineIndex: 0))
        XCTAssertNil(seeker.targetNotFoundPath)

        // 2) Transient error preserves pending target and retry resumes to resolve it.
        let retrySeeker = PullRequestDiffTargetSeeker()
        retrySeeker.reset(with: PullRequestDiffPage(headSha: "sha", files: [makeFile("a.swift")], nextCursor: "p1"))
        var shouldFailP2 = true
        let firstAttempt = await retrySeeker.seekTarget(path: "target.swift") { cursor in
            if cursor == "p1" { return PullRequestDiffPage(headSha: "sha", files: [makeFile("b.swift")], nextCursor: "p2") }
            if cursor == "p2" && shouldFailP2 { throw GoatCoreError.rpcFailure(message: "offline") }
            return PullRequestDiffPage(headSha: "sha", files: [makeFile("target.swift")], nextCursor: nil)
        }
        XCTAssertNil(firstAttempt)
        XCTAssertEqual(retrySeeker.pendingTargetPath, "target.swift", "Pending target must survive transient pagination error")
        XCTAssertNotNil(retrySeeker.moreError)
        XCTAssertNil(retrySeeker.lastResolvedTarget, "Must not schedule scroll anchor before file loads")

        shouldFailP2 = false
        let recovered = await retrySeeker.loadMoreAndResumePending { _ in
            PullRequestDiffPage(headSha: "sha", files: [makeFile("target.swift")], nextCursor: nil)
        }
        XCTAssertEqual(recovered?.path, "target.swift")
        XCTAssertEqual(recovered?.anchorID, PRInlineReviewDiffContent.fileAnchorID(for: "target.swift"))
        XCTAssertNil(retrySeeker.pendingTargetPath)

        // 3) Concurrent jump during in-flight pagination is preserved and resolved after in-flight fetch returns.
        let concurrentSeeker = PullRequestDiffTargetSeeker()
        concurrentSeeker.reset(with: PullRequestDiffPage(headSha: "sha", files: [makeFile("p0.swift")], nextCursor: "p1"))
        var gate: CheckedContinuation<PullRequestDiffPage, any Error>?
        let firstTask = Task { @MainActor in
            await concurrentSeeker.seekTarget(path: "first.swift") { cursor in
                if cursor == "p1" {
                    return try await withCheckedThrowingContinuation { gate = $0 }
                }
                return PullRequestDiffPage(headSha: "sha", files: [makeFile("second.swift")], nextCursor: nil)
            }
        }
        await Task.yield()
        let duringInFlight = await concurrentSeeker.seekTarget(path: "second.swift") { _ in
            PullRequestDiffPage(headSha: "sha", files: [], nextCursor: nil)
        }
        XCTAssertNil(duringInFlight)
        XCTAssertEqual(concurrentSeeker.pendingTargetPath, "second.swift")
        gate?.resume(returning: PullRequestDiffPage(headSha: "sha", files: [makeFile("p1.swift")], nextCursor: "p2"))
        let concurrentResolved = await firstTask.value
        XCTAssertEqual(concurrentResolved?.path, "second.swift")

        // 4) Exhausted pagination without file sets targetNotFoundPath and schedules no anchor.
        let missingSeeker = PullRequestDiffTargetSeeker()
        missingSeeker.reset(with: PullRequestDiffPage(headSha: "sha", files: [makeFile("only.swift")], nextCursor: nil))
        let missing = await missingSeeker.seekTarget(path: "ghost.swift") { _ in
            PullRequestDiffPage(headSha: "sha", files: [], nextCursor: nil)
        }
        XCTAssertNil(missing)
        XCTAssertEqual(missingSeeker.targetNotFoundPath, "ghost.swift")
        XCTAssertNil(missingSeeker.lastResolvedTarget)
    }

    func testPreviewDemoThreadsExposeOpenPRDraftInStackAndStackedMerge() async throws {
        let client = PreviewGoatCoreClient()

        // 1. Thread with an open PR on its branch (thr-keychain -> #6528, ready 2-layer stack)
        let openRef = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        let openGit = try await client.loadThreadGitStatus(thread: openRef)
        XCTAssertEqual(openGit.pr?.number, 6528)
        XCTAssertEqual(openGit.pr?.state, "open")
        XCTAssertEqual(openGit.pr?.url, "https://github.com/goat-si/goat/pull/6528")
        let openMenu = ThreadGitActionsLogic.buildMenuItems(status: openGit, isBusy: false)
        XCTAssertEqual(openMenu.first(where: { $0.id == .pr })?.kind, .openPR)
        XCTAssertEqual(openMenu.first(where: { $0.id == .pr })?.label, "View PR")

        let openChrome = try await client.loadThreadChrome(threadID: "thr-keychain")
        XCTAssertEqual(openChrome.gitStatus?.openChangeRequest?.number, 6528)
        XCTAssertEqual(openChrome.gitStatus?.openChangeRequest?.url, "https://github.com/goat-si/goat/pull/6528")

        let openLinks = try await client.loadThreadLinkedPullRequests(thread: openRef)
        XCTAssertEqual(openLinks.first?.number, 6528)
        XCTAssertEqual(openLinks.first?.isDraft, false)

        let parsedOpenRoute = try XCTUnwrap(PullRequestLinkParser.route(
            fromURL: "https://github.com/goat-si/goat/pull/6528", environmentId: "mac-studio", projectId: "", threadId: "thr-keychain"
        ))
        guard case .pullRequest(let envId, let projectId, let repo, let num, let host, let tid, let navUrl) = parsedOpenRoute else {
            return XCTFail("Expected .pullRequest route")
        }
        let urlTarget = GoatPullRequestTarget(environmentId: envId, projectId: projectId, repository: repo, number: num, host: host, threadId: tid, navigationUrl: navUrl)
        let openDetail = try await client.loadPullRequestDetailV2(target: urlTarget)
        let loadedOpenStack = try await client.loadPullRequestStack(target: urlTarget)
        let openStack = try XCTUnwrap(loadedOpenStack)
        let updatedLabels = try await client.setPullRequestLabels(target: urlTarget, labels: ["docs"], applied: true)
        XCTAssertTrue(updatedLabels.contains(where: { $0.name == "docs" }))
        let stackEval = PullRequestStackMergeEvaluator.evaluate(
            stack: openStack, number: openDetail.entry.number, singular: openDetail.entry.changeRequestSingular,
            supportsStackActions: openDetail.capabilities.supportsStackActions, isStackLoaded: true, stackLoadError: nil
        )
        XCTAssertNil(stackEval.blockedReason, "Open PR #6528 stack must be ready for stacked merge")
        XCTAssertEqual(stackEval.layers.map(\.number), [6524, 6528])
        XCTAssertEqual(stackEval.heads.count, 2)

        // 2. Thread with a draft PR in a stack (thr-ci-nightly -> #6540)
        let draftRef = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
        let draftGit = try await client.loadThreadGitStatus(thread: draftRef)
        XCTAssertEqual(draftGit.pr?.number, 6540)
        XCTAssertEqual(draftGit.pr?.state, "open")
        XCTAssertEqual(draftGit.pr?.url, "https://github.com/goat-si/pen/pull/6540")
        let draftMenu = ThreadGitActionsLogic.buildMenuItems(status: draftGit, isBusy: false)
        XCTAssertEqual(draftMenu.first(where: { $0.id == .pr })?.kind, .openPR)

        let draftChrome = try await client.loadThreadChrome(threadID: "thr-ci-nightly")
        XCTAssertEqual(draftChrome.gitStatus?.openChangeRequest?.number, 6540)

        let draftLinks = try await client.loadThreadLinkedPullRequests(thread: draftRef)
        XCTAssertEqual(draftLinks.first?.number, 6540)
        XCTAssertEqual(draftLinks.first?.isDraft, true)
        XCTAssertEqual(draftLinks.first?.stack, PullRequestStackPosition(position: 2, total: 2))

        let draftTarget = GoatPullRequestTarget(
            environmentId: "cc-linux-01", projectId: "", repository: "goat-si/pen", number: 6540
        )
        let draftDetail = try await client.loadPullRequestDetailV2(target: draftTarget)
        XCTAssertTrue(draftDetail.entry.isDraft)
        let loadedDraftStack = try await client.loadPullRequestStack(target: draftTarget)
        let draftStack = try XCTUnwrap(loadedDraftStack)
        XCTAssertEqual(draftStack.layers.map(\.number), [6538, 6540])
        XCTAssertEqual(draftStack.layers.last?.isDraft, true)
    }

    func testPRSearchSurfacesUseNativeSearchableInsteadOfInlineSearchField() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/PRs")
        for filename in [
            "PullRequestsView.swift",
            "PullRequestReviewersView.swift",
            "PullRequestLabelsView.swift",
            "PullRequestFilterSearchView.swift",
        ] {
            let source = try String(contentsOf: root.appendingPathComponent(filename), encoding: .utf8)
            XCTAssertFalse(source.contains("GoatSearchField("), "\(filename) must use native .searchable (P6G4-14)")
            XCTAssertTrue(source.contains(".searchable("), "\(filename) must attach .searchable (P6G4-14)")
        }
    }
}
