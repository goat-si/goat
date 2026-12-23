import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S12PullRequestsPass8Tests: XCTestCase {
    private final class FlakyStackClient: GoatCoreClientProtocol, @unchecked Sendable {
        let base = PreviewGoatCoreClient()
        private let lock = NSLock()
        private var _failNextStackLoad = true
        private var _stackCallCount = 0
        private var _suspendFirstDiff = false
        private var diffStartedContinuation: CheckedContinuation<Void, Never>?
        private var diffReleaseContinuation: CheckedContinuation<Void, Never>?
        private var diffHasStarted = false
        private var stackAttempted = false
        private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }

        var failNextStackLoad: Bool {
            get { lock.withLock { _failNextStackLoad } }
            set { lock.withLock { _failNextStackLoad = newValue } }
        }
        var stackCallCount: Int { lock.withLock { _stackCallCount } }
        var suspendFirstDiff: Bool {
            get { lock.withLock { _suspendFirstDiff } }
            set { lock.withLock { _suspendFirstDiff = newValue } }
        }

        func waitUntilLoadAllReadyForInterleave() async {
            let ready = lock.withLock { diffHasStarted && stackAttempted }
            if ready { return }
            await withCheckedContinuation { cont in
                let resumeNow = lock.withLock { () -> Bool in
                    if diffHasStarted && stackAttempted { return true }
                    diffStartedContinuation = cont
                    return false
                }
                if resumeNow { cont.resume() }
            }
        }

        func releaseSuspendedDiff() {
            let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                let pending = diffReleaseContinuation
                diffReleaseContinuation = nil
                return pending
            }
            cont?.resume()
        }

        func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
            try await base.loadPullRequestDetailV2(target: target)
        }
        func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
            try await base.loadPullRequestActivity(target: target)
        }
        func loadPullRequestDiff(target: GoatPullRequestTarget, commit: String?, cursor: String?) async throws -> PullRequestDiffPage {
            let shouldSuspend = lock.withLock { () -> Bool in
                guard _suspendFirstDiff else { return false }
                _suspendFirstDiff = false
                return true
            }
            if shouldSuspend {
                await withCheckedContinuation { cont in
                    let startCont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                        diffReleaseContinuation = cont
                        diffHasStarted = true
                        guard stackAttempted else { return nil }
                        let pending = diffStartedContinuation
                        diffStartedContinuation = nil
                        return pending
                    }
                    startCont?.resume()
                }
            }
            return try await base.loadPullRequestDiff(target: target, commit: commit, cursor: cursor)
        }
        func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
            try await base.loadPullRequestFilesViewed(target: target)
        }
        func loadPullRequestChangeBreakdown(target: GoatPullRequestTarget) async throws -> [PullRequestChangeBreakdownItem] {
            try await base.loadPullRequestChangeBreakdown(target: target)
        }
        func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
            try await base.loadPullRequestChecks(target: target)
        }
        func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
            try await base.loadPullRequestLinkedThreads(target: target)
        }
        func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
            try await base.loadPullRequestReviewGuide(target: target)
        }
        func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
            let (shouldFail, startCont) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                _stackCallCount += 1
                stackAttempted = true
                let fail: Bool
                if _failNextStackLoad {
                    _failNextStackLoad = false
                    fail = true
                } else {
                    fail = false
                }
                let pending: CheckedContinuation<Void, Never>?
                if diffHasStarted {
                    pending = diffStartedContinuation
                    diffStartedContinuation = nil
                } else {
                    pending = nil
                }
                return (fail, pending)
            }
            startCont?.resume()
            if shouldFail {
                throw NSError(domain: "S12Pass8Test", code: 1, userInfo: [NSLocalizedDescriptionKey: "Stack service temporarily unavailable."])
            }
            return try await base.loadPullRequestStack(target: target)
        }

        // Unused protocol stubs
        func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unused() }
        func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
        func reconnectMachine(id: String) async throws -> MachineSummary { throw unused() }
        func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
        func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unused() }
        func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unused() }
        func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unused() }
        func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unused() }
        func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unused() }
        func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unused() }
        func answerDecision(decisionID: String, answer: String) async throws { throw unused() }
        func snoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
        func unsnoozeInboxItem(itemID: String) async throws { throw unused() }
        func markInboxItemRead(itemID: String) async throws { throw unused() }
        func markAllInboxRead() async throws { throw unused() }
        func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unused() }
        func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unused() }
        func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unused() }
        func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unused() }
        func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unused() }
        func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unused() }
        func cancelOutboxMessage(entryID: String) async throws { throw unused() }
        func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unused() }
        func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unused() }
        func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unused() }
        func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unused() }
        func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unused() }
        func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unused() }
        func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unused() }
        func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unused() }
        func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unused() }
        func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unused() }
        func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unused() }
        func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unused() }
        func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unused() }
        func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unused() }
        func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
        func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unused() }
        func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unused() }
        func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
        func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
        func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
        func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused() }
        func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused() }
        func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused() }
        func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused() }
    }

    private func sourcesURL() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/PRs", isDirectory: true)
    }

    /// P8B2-01: Stack layers with `state == .draft` report draft-ready copy instead of closed-layer copy.
    func testStackMergeEvaluatorTreatsDraftStateLayerAsDraftNotClosed() {
        let stack = PullRequestStackRecord(
            number: 11,
            baseBranch: "main",
            layers: [
                PullRequestStackLayer(
                    projectId: "proj-a",
                    repository: "goat-si/goat",
                    number: 101,
                    title: "Base layer",
                    headBranch: "feat/base",
                    headSha: "sha-101",
                    state: .draft,
                    isDraft: false,
                    position: 1,
                    total: 2,
                    isCurrent: false
                ),
                PullRequestStackLayer(
                    projectId: "proj-a",
                    repository: "goat-si/goat",
                    number: 102,
                    title: "Top layer",
                    headBranch: "feat/top",
                    headSha: "sha-102",
                    state: .open,
                    isDraft: false,
                    position: 2,
                    total: 2,
                    isCurrent: true
                ),
            ],
            isFresh: true
        )

        let eval = PullRequestStackMergeEvaluator.evaluate(
            stack: stack,
            number: 102,
            singular: "pull request",
            supportsStackActions: true,
            isStackLoaded: true,
            stackLoadError: nil
        )
        XCTAssertEqual(eval.blockedReason, "Mark every layer being merged ready for review.")

        // A genuinely closed layer still reports closed-layer copy.
        let closedStack = PullRequestStackRecord(
            number: 11,
            baseBranch: "main",
            layers: [
                PullRequestStackLayer(
                    projectId: "proj-a",
                    repository: "goat-si/goat",
                    number: 101,
                    title: "Closed base",
                    headBranch: "feat/base",
                    headSha: "sha-101",
                    state: .closed,
                    isDraft: false,
                    position: 1,
                    total: 2,
                    isCurrent: false
                ),
                stack.layers[1],
            ],
            isFresh: true
        )
        let closedEval = PullRequestStackMergeEvaluator.evaluate(
            stack: closedStack,
            number: 102,
            singular: "pull request",
            supportsStackActions: true,
            isStackLoaded: true,
            stackLoadError: nil
        )
        XCTAssertEqual(closedEval.blockedReason, "Reopen the closed layers before merging this stack.")
    }

    /// P8B2-02: `reloadStack()` recovers cleanly from a failed stack lookup.
    func testReloadStackRecoversFromFailedStackLoad() async {
        let client = FlakyStackClient()
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: client, preferences: prefs)
        let target = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 6528
        )
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator)

        await vm.loadAll()
        XCTAssertFalse(vm.isStackLoaded)
        XCTAssertNotNil(vm.stackLoadError)
        XCTAssertNil(vm.stack)

        await vm.reloadStack()
        XCTAssertTrue(vm.isStackLoaded)
        XCTAssertNil(vm.stackLoadError)
        XCTAssertEqual(vm.stack?.number, 6524)
        XCTAssertEqual(client.stackCallCount, 2)
    }

    /// Terra R1 P1: A slower `loadAll()` carrying a stale failed stack must not overwrite a newer `reloadStack()` recovery.
    func testReloadStackWinsOverInFlightLoadAllStaleStackFailure() async {
        let client = FlakyStackClient()
        client.failNextStackLoad = true
        client.suspendFirstDiff = true
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        let coordinator = PullRequestCoordinatorStore(client: client, preferences: prefs)
        let target = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 6528
        )
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator)

        let loadTask = Task { await vm.loadAll() }
        await client.waitUntilLoadAllReadyForInterleave()

        // While loadAll() is suspended on diff (with a stale failing stackRes), retry succeeds.
        await vm.reloadStack()
        XCTAssertTrue(vm.isStackLoaded)
        XCTAssertNil(vm.stackLoadError)
        XCTAssertEqual(vm.stack?.number, 6524)

        // Release loadAll(); its older stack failure must not clobber the recovered stack.
        client.releaseSuspendedDiff()
        await loadTask.value
        XCTAssertTrue(vm.isStackLoaded)
        XCTAssertNil(vm.stackLoadError)
        XCTAssertEqual(vm.stack?.number, 6524)
    }

    /// P8B2-01, P8B2-02, P8B2-03 source parity checks on Overview, Detail, File, Reviewers, and DetailViewModel.
    func testPass8OverviewMergeDraftAndTerminologyGuards() throws {
        let dir = sourcesURL()
        let overview = try String(contentsOf: dir.appendingPathComponent("PullRequestOverviewContentView.swift"), encoding: .utf8)
        let detail = try String(contentsOf: dir.appendingPathComponent("PullRequestDetailView.swift"), encoding: .utf8)
        let fileScreen = try String(contentsOf: dir.appendingPathComponent("PullRequestFileScreenView.swift"), encoding: .utf8)
        let reviewers = try String(contentsOf: dir.appendingPathComponent("PullRequestReviewersView.swift"), encoding: .utf8)
        let labels = try String(contentsOf: dir.appendingPathComponent("PullRequestLabelsView.swift"), encoding: .utf8)
        let vm = try String(contentsOf: dir.appendingPathComponent("PullRequestDetailViewModel.swift"), encoding: .utf8)

        // P9O2-03: Live Reviewers & Labels sheets render "#number · repository" principal subtitle (plain string, no locale comma)
        XCTAssertTrue(reviewers.contains("ToolbarItem(placement: .principal)"))
        XCTAssertTrue(reviewers.contains("PullRequestNumberFormatting.targetSubtitle(number: target.number, repository: target.repository)"))
        XCTAssertTrue(labels.contains("ToolbarItem(placement: .principal)"))
        XCTAssertTrue(labels.contains("PullRequestNumberFormatting.targetSubtitle(number: target.number, repository: target.repository)"))

        // P8B2-02 & P9O2-02 & P10O1-05: auto-merge pending / conflict copy via PullRequestMergeButtonPresentation, offline guard, Retry stack lookup
        XCTAssertTrue(overview.contains("detail.autoMergeMethod == nil"))
        XCTAssertTrue(overview.contains("PullRequestMergeButtonPresentation.resolve("))
        XCTAssertTrue(overview.contains("if !viewModel.isConnected {"))
        XCTAssertTrue(overview.contains("ForgeText.reconnectToMerge.string(locale)"))
        XCTAssertTrue(overview.contains("ForgeText.retryStack.string(locale)"))

        // P8B2-03: stack footer & changeRequestSingular terminology
        XCTAssertTrue(overview.contains("ForgeText.stackHint.format(locale, stack.baseBranch)"))
        XCTAssertTrue(overview.contains("ForgeText.reopenTerm.format(locale, ForgeText.term(entry.changeRequestSingular, locale: locale))"))
        XCTAssertTrue(detail.contains("(isOpen ? ForgeText.closeTerm : .reopenTerm).format(effectiveLocale, term)"))
        let english = Locale(identifier: "en")
        XCTAssertEqual(ForgeText.closeTerm.format(english, ForgeText.term("merge request", locale: english)), "Close merge request")
        XCTAssertEqual(ForgeText.reopenTerm.format(english, ForgeText.term("pull request", locale: english)), "Reopen pull request")
        XCTAssertEqual(ForgeText.reconnectToMerge.string(english), "Reconnect to merge")
        XCTAssertEqual(ForgeText.retryStack.string(english), "Retry stack lookup")
        XCTAssertTrue(detail.contains("Work on \\(singular)"))
        XCTAssertTrue(fileScreen.contains("detail?.entry.changeRequestSingular ?? \"pull request\""))

        // P8B2-01: draft state treated as open in Reviewers & live checks refresh
        XCTAssertTrue(reviewers.contains("detail.entry.state == .open || detail.entry.state == .draft"))
        XCTAssertTrue(vm.contains("current.entry.state == .open || current.entry.state == .draft"))
    }

    /// Terra R2 P2: URL-target label mutation persists across subsequent detail and label-candidate reads.
    func testPreviewURLTargetLabelMutationPersistsAcrossReads() async throws {
        let client = PreviewGoatCoreClient()
        let urlTarget = GoatPullRequestTarget(
            environmentId: "mac-studio",
            projectId: "",
            repository: "goat-si/goat",
            number: 6528
        )
        _ = try await client.setPullRequestLabels(target: urlTarget, labels: ["docs"], applied: true)
        let refreshedDetail = try await client.loadPullRequestDetailV2(target: urlTarget)
        XCTAssertTrue(refreshedDetail.entry.labels.contains(where: { $0.name == "docs" }))

        let refreshedCandidates = try await client.loadPullRequestLabelCandidates(target: urlTarget)
        let docsCandidate = try XCTUnwrap(refreshedCandidates.labels.first(where: { $0.name == "docs" }))
        XCTAssertTrue(docsCandidate.isApplied)
    }

    /// P9O2-01: Action success messages use `changeRequestSingular` ("merge request" on GitLab).
    func testActionSuccessMessageUsesChangeRequestSingular() {
        XCTAssertEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .merge(method: .squash), singular: "merge request"), "Merge request merged.")
        XCTAssertEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .close, singular: "merge request"), "Merge request closed.")
        XCTAssertEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .reopen, singular: "merge request"), "Merge request reopened.")
        XCTAssertEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .revert, singular: "merge request"), "Revert merge request created.")
        XCTAssertEqual(PullRequestDetailViewModel.actionSuccessMessage(for: .merge(method: .squash)), "Pull request merged.")
    }

    /// Preview fixtures carry projectId across git status, PR info, and thread chrome so View PR resolves to `.pullRequest`.
    func testPreviewFixturesResolveViewPRRouteWithProjectId() async throws {
        let client = PreviewGoatCoreClient()
        let registry = GoatDestinationRegistry()
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        PullRequestsDestinations.register(into: registry, coordinator: PullRequestCoordinatorStore(client: client, preferences: prefs))
        let nav = GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })

        let keychainRef = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        let keychainStatus = try await client.loadThreadGitStatus(thread: keychainRef)
        // The fixtures use the thread records' project ids (P10T1-10).
        let goatProjectID = PreviewGoatCoreFixtures.goatProjectID
        let nightlyProjectID = PreviewGoatCoreFixtures.unrecordedProjectID
        XCTAssertEqual(keychainStatus.projectId, goatProjectID)
        XCTAssertEqual(keychainStatus.pr?.projectId, goatProjectID)
        let keychainRoute = try XCTUnwrap(ThreadGitPullRequestRouting.route(thread: keychainRef, status: keychainStatus))
        XCTAssertEqual(
            keychainRoute,
            .pullRequest(
                environmentId: "mac-studio",
                projectId: goatProjectID,
                repository: "goat-si/goat",
                number: 6528,
                host: "github.com",
                threadId: "thr-keychain",
                navigationUrl: "https://github.com/goat-si/goat/pull/6528"
            )
        )
        XCTAssertTrue(ThreadGitPullRequestRouting.canOpen(route: keychainRoute, navigator: nav))
        let keychainChrome = try await client.loadThreadChrome(threadID: "thr-keychain")
        XCTAssertEqual(keychainChrome.projectId, goatProjectID)
        XCTAssertNotNil(
            ThreadChromeDestinations.routed(through: nav, thread: keychainRef, client: client)
                .resolved(projectId: keychainChrome.projectId)
                .openChangeRequest
        )

        let nightlyRef = GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-ci-nightly")
        let nightlyStatus = try await client.loadThreadGitStatus(thread: nightlyRef)
        XCTAssertEqual(nightlyStatus.projectId, nightlyProjectID)
        XCTAssertEqual(nightlyStatus.pr?.projectId, nightlyProjectID)
        let nightlyRoute = try XCTUnwrap(ThreadGitPullRequestRouting.route(thread: nightlyRef, status: nightlyStatus))
        XCTAssertEqual(
            nightlyRoute,
            .pullRequest(
                environmentId: "cc-linux-01",
                projectId: nightlyProjectID,
                repository: "goat-si/pen",
                number: 6540,
                host: "github.com",
                threadId: "thr-ci-nightly",
                navigationUrl: "https://github.com/goat-si/pen/pull/6540"
            )
        )
        XCTAssertTrue(ThreadGitPullRequestRouting.canOpen(route: nightlyRoute, navigator: nav))
        let nightlyChrome = try await client.loadThreadChrome(threadID: "thr-ci-nightly")
        XCTAssertEqual(nightlyChrome.projectId, nightlyProjectID)
        XCTAssertNotNil(
            ThreadChromeDestinations.routed(through: nav, thread: nightlyRef, client: client)
                .resolved(projectId: nightlyChrome.projectId)
                .openChangeRequest
        )
    }
}
