import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Mock client capturing exact arguments passed by Git ViewModels without relying on wall-clock timing.
private final class SpyGitCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    var status: ThreadGitStatusSnapshot
    var branchPages: [String?: ThreadGitBranchPage]
    var forcedError: GoatCoreError?

    private(set) var actionRequests: [ThreadGitActionRequest] = []
    private(set) var createdBranches: [String] = []
    private(set) var checkedOutBranches: [String] = []
    private(set) var createdWorktrees: [ThreadGitCreateWorktreeInput] = []
    private(set) var pullCount = 0

    init(
        status: ThreadGitStatusSnapshot,
        branchPages: [String?: ThreadGitBranchPage] = [nil: ThreadGitBranchPage(branches: [])]
    ) {
        self.status = status
        self.branchPages = branchPages
    }

    private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }
    private func withStatus(
        refName: String? = nil,
        isDefaultRef: Bool? = nil,
        hasUpstream: Bool? = nil,
        behindCount: Int? = nil,
        clearPR: Bool = false
    ) -> ThreadGitStatusSnapshot {
        ThreadGitStatusSnapshot(
            isRepo: status.isRepo,
            refName: refName ?? status.refName,
            isDefaultRef: isDefaultRef ?? status.isDefaultRef,
            hasPrimaryRemote: status.hasPrimaryRemote,
            hasUpstream: hasUpstream ?? status.hasUpstream,
            hasWorkingTreeChanges: status.hasWorkingTreeChanges,
            workingTreeFiles: status.workingTreeFiles,
            aheadCount: status.aheadCount,
            behindCount: behindCount ?? status.behindCount,
            aheadOfDefaultCount: status.aheadOfDefaultCount,
            pr: clearPR ? nil : status.pr,
            sourceControlProviderKind: status.sourceControlProviderKind,
            worktreePath: status.worktreePath,
            capabilities: status.capabilities
        )
    }

    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        try lock.withLock { if let e = forcedError { throw e }; return status }
    }
    func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try lock.withLock { if let e = forcedError { throw e }; return branchPages[cursor] ?? ThreadGitBranchPage(branches: []) }
    }
    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        try lock.withLock {
            if let e = forcedError { throw e }
            actionRequests.append(input)
            return ThreadGitActionOutcome(summary: "ok", updatedStatus: status)
        }
    }
    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try lock.withLock {
            if let e = forcedError { throw e }
            pullCount += 1
            status = withStatus(behindCount: 0)
            return ThreadGitActionOutcome(summary: "Pulled", updatedStatus: status)
        }
    }
    func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try lock.withLock {
            if let e = forcedError { throw e }
            createdBranches.append(branchName)
            status = withStatus(refName: branchName, isDefaultRef: false, hasUpstream: false, behindCount: 0, clearPR: true)
            return status
        }
    }
    func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try lock.withLock {
            if let e = forcedError { throw e }
            checkedOutBranches.append(branchName)
            status = withStatus(refName: branchName, isDefaultRef: branchName == "main")
            return status
        }
    }
    func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot {
        try lock.withLock {
            if let e = forcedError { throw e }
            createdWorktrees.append(input)
            return status
        }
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

@MainActor
final class ThreadGitTests: XCTestCase {
    private let thread = GoatThreadRef(environmentId: "env-studio", threadId: "thr-ios-scaffold")

    // MARK: - Disabled Reasons & Terminology (RN parity)

    func testDisabledReasonsCoverEveryBranchConditionAndTerminology() {
        let cleanNoOrigin = ThreadGitStatusSnapshot(
            isRepo: true, refName: "main", isDefaultRef: true,
            hasPrimaryRemote: false, hasUpstream: false, hasWorkingTreeChanges: false,
            aheadCount: 0, behindCount: 0, sourceControlProviderKind: .github
        )
        let cleanRows = ThreadGitActionsLogic.buildSheetMenuRows(status: cleanNoOrigin, isBusy: false)
        XCTAssertEqual(cleanRows.map(\.item.label), ["Commit", "Push", "Create PR"])
        XCTAssertEqual(cleanRows[0].disabledReason, "Worktree is clean. Make changes before committing.")
        XCTAssertEqual(cleanRows[1].disabledReason, #"Add an "origin" remote before pushing."#)
        XCTAssertEqual(cleanRows[2].disabledReason, #"Add an "origin" remote before creating a PR."#)

        let detached = ThreadGitStatusSnapshot(
            isRepo: true, refName: nil, hasPrimaryRemote: true, hasUpstream: false,
            hasWorkingTreeChanges: false, aheadCount: 2, sourceControlProviderKind: .gitlab
        )
        let detachedRows = ThreadGitActionsLogic.buildSheetMenuRows(status: detached, isBusy: false)
        XCTAssertEqual(detachedRows[2].item.label, "Create MR")
        XCTAssertEqual(detachedRows[1].disabledReason, "Detached HEAD: checkout a branch before pushing.")
        XCTAssertEqual(detachedRows[2].disabledReason, "Detached HEAD: checkout a branch before creating an MR.")

        let dirty = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/x", hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: true,
            workingTreeFiles: [ThreadGitWorkingTreeFile(path: "a.swift", insertions: 2, deletions: 1)],
            aheadCount: 1
        )
        let dirtyRows = ThreadGitActionsLogic.buildSheetMenuRows(status: dirty, isBusy: false)
        XCTAssertFalse(dirtyRows[0].item.disabled)
        XCTAssertEqual(dirtyRows[0].descriptionText, "1 file changed")
        XCTAssertEqual(dirtyRows[1].disabledReason, "Commit or stash local changes before pushing.")

        let behind = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/x", hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: false, aheadCount: 1, behindCount: 2, aheadOfDefaultCount: 1
        )
        let behindRows = ThreadGitActionsLogic.buildSheetMenuRows(status: behind, isBusy: false)
        XCTAssertEqual(behindRows[1].disabledReason, "Branch is behind upstream. Pull/rebase before pushing.")
        XCTAssertEqual(behindRows[2].disabledReason, "Branch is behind upstream. Pull/rebase before creating a PR.")

        let upToDate = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/x", hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: false, aheadCount: 0, behindCount: 0, aheadOfDefaultCount: 0
        )
        let upToDateRows = ThreadGitActionsLogic.buildSheetMenuRows(status: upToDate, isBusy: false)
        XCTAssertEqual(upToDateRows[1].disabledReason, "No local commits to push.")
        XCTAssertEqual(upToDateRows[2].disabledReason, "No local commits to include in a PR.")

        let busyRows = ThreadGitActionsLogic.buildSheetMenuRows(status: dirty, isBusy: true)
        XCTAssertTrue(busyRows.allSatisfy { $0.item.disabled && $0.disabledReason == "Git action in progress." })

        let readOnlyWithOpenPR = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/x", hasPrimaryRemote: true, hasUpstream: true,
            hasWorkingTreeChanges: true, aheadCount: 1,
            pr: ThreadGitPullRequestInfo(number: 42, state: "open", url: "https://github.com/goat-si/goat/pull/42"),
            capabilities: ThreadGitCapabilities(canWriteSourceControl: false)
        )
        let readOnlyRows = ThreadGitActionsLogic.buildSheetMenuRows(status: readOnlyWithOpenPR, isBusy: false)
        XCTAssertTrue(readOnlyRows[0].item.disabled)
        XCTAssertEqual(readOnlyRows[0].disabledReason, "This connection cannot change source control.")
        XCTAssertTrue(readOnlyRows[1].item.disabled)
        XCTAssertEqual(readOnlyRows[1].disabledReason, "This connection cannot change source control.")
        XCTAssertEqual(readOnlyRows[2].item.label, "View PR")
        XCTAssertFalse(readOnlyRows[2].item.disabled)
        XCTAssertEqual(readOnlyRows[2].detail, "PR #42 open")
    }

    // MARK: - Pull Latest Visibility & Capability (U5-34)

    func testPullLatestRowVisibilityAndUnsupportedHint() {
        let supportedSingle = ThreadGitActionsLogic.pullLatestRow(
            behindCount: 1, canWriteSourceControl: true, busy: false, isRepo: true, gitPullSupported: true
        )
        XCTAssertFalse(supportedSingle.disabled)
        XCTAssertEqual(supportedSingle.description, "1 commit behind upstream")

        let unsupported = ThreadGitActionsLogic.pullLatestRow(
            behindCount: 3, canWriteSourceControl: true, busy: false, isRepo: true, gitPullSupported: false
        )
        XCTAssertTrue(unsupported.disabled)
        XCTAssertEqual(unsupported.description, ThreadGitActionsLogic.pullUnavailableHint)

        let readOnly = ThreadGitActionsLogic.pullLatestRow(
            behindCount: 2, canWriteSourceControl: false, busy: false, isRepo: true, gitPullSupported: true
        )
        XCTAssertTrue(readOnly.disabled)
        XCTAssertEqual(readOnly.description, ThreadGitActionsLogic.readOnlySourceControlReason)
    }

    // MARK: - Default Branch Confirmation Copy & Branch Name Sanitization

    func testDefaultBranchDialogCopyForAllFourActionsAndMR() {
        let push = ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(action: .push, branchName: "main")
        XCTAssertEqual(push.title, "Push to default branch?")
        XCTAssertEqual(push.continueLabel, "Push to main")

        let createPR = ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(action: .createPR, branchName: "main")
        XCTAssertEqual(createPR.title, "Push & create PR from default branch?")
        XCTAssertEqual(createPR.continueLabel, "Push & create PR")

        let commitPush = ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(action: .commitPush, branchName: "main")
        XCTAssertEqual(commitPush.title, "Commit & push to default branch?")
        XCTAssertEqual(commitPush.continueLabel, "Commit & push to main")

        let commitPushMR = ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(
            action: .commitPushPR, branchName: "main", terminology: .mergeRequest
        )
        XCTAssertEqual(commitPushMR.title, "Commit, push & create MR from default branch?")
        XCTAssertEqual(commitPushMR.continueLabel, "Commit, push & create MR")
        XCTAssertTrue(commitPushMR.description.contains("an MR"))
    }

    func testSanitizeAndAutoFeatureBranchCollisionHandling() {
        XCTAssertEqual(ThreadGitActionsLogic.sanitizeFeatureBranchName("My Mobile Polish!"), "feature/my-mobile-polish")
        XCTAssertEqual(ThreadGitActionsLogic.sanitizeFeatureBranchName("fix/Auth Bug"), "fix/auth-bug")
        XCTAssertEqual(ThreadGitActionsLogic.sanitizeFeatureBranchName("   "), "feature/update")

        let resolved = ThreadGitActionsLogic.resolveAutoFeatureBranchName(
            existingBranchNames: ["feature/update", "feature/update-2/child", "FEATURE/UPDATE-3"]
        )
        XCTAssertEqual(resolved, "feature/update-4")
    }

    // MARK: - GitOverviewViewModel

    func testGitOverviewViewModelBehaviorAndConditionalPullLatest() async throws {
        let feedback = ThreadGitActionFeedbackStore()
        let cleanStatus = ThreadGitStatusSnapshot(
            isRepo: true, refName: "main", isDefaultRef: true,
            hasPrimaryRemote: false, hasUpstream: false, hasWorkingTreeChanges: false,
            aheadCount: 0, behindCount: 0
        )
        let spy = SpyGitCoreClient(status: cleanStatus)
        let vm = GitOverviewViewModel(thread: thread, client: spy, feedbackStore: feedback)
        await vm.load()

        XCTAssertEqual(vm.currentBranchLabel, "main")
        XCTAssertEqual(vm.statusSummary, "Clean")
        XCTAssertFalse(vm.shouldShowPullLatest)
        XCTAssertNil(vm.pullLatestRow)
        XCTAssertTrue(vm.menuRows.allSatisfy(\.item.disabled))

        // Switch status to behind + ahead on default branch and refresh (U5-31, U5-34).
        spy.status = ThreadGitStatusSnapshot(
            isRepo: true, refName: "main", isDefaultRef: true,
            hasPrimaryRemote: true, hasUpstream: true, hasWorkingTreeChanges: false,
            aheadCount: 2, behindCount: 3
        )
        await vm.refresh()
        XCTAssertTrue(vm.shouldShowPullLatest)
        XCTAssertEqual(vm.pullLatestRow?.description, "3 commits behind upstream")

        let pulled = await vm.pullLatest()
        XCTAssertNotNil(pulled)
        XCTAssertEqual(spy.pullCount, 1)
        XCTAssertFalse(vm.shouldShowPullLatest)

        // Ahead on default branch -> Push routes to GitConfirm.
        let pushRow = try XCTUnwrap(vm.menuRows.first(where: { $0.item.id == .push }))
        XCTAssertFalse(pushRow.item.disabled)
        XCTAssertEqual(vm.resolveSelection(for: pushRow), .navigate(.gitConfirm(thread, confirmAction: .push)))

        // Feature branch with open PR -> Push dismisses & runs; View PR prefers in-app `.pullRequest`
        // when registered and falls back to the external browser otherwise (P15C-03, P10T1-04).
        spy.status = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/ship", isDefaultRef: false,
            hasPrimaryRemote: true, hasUpstream: true, aheadCount: 1,
            pr: ThreadGitPullRequestInfo(number: 9, state: "open", url: "https://github.com/goat-si/goat/pull/9"),
            projectId: "proj-goat"
        )
        await vm.refresh()
        let featPushRow = try XCTUnwrap(vm.menuRows.first(where: { $0.item.id == .push }))
        XCTAssertEqual(
            vm.resolveSelection(for: featPushRow),
            .dismissAndRunAction(ThreadGitActionRequest(action: .push))
        )
        XCTAssertTrue(vm.visibleMenuRows(canOpenPullRequest: false).contains(where: { $0.item.kind == .openPR }))
        let prRow = try XCTUnwrap(vm.visibleMenuRows(canOpenPullRequest: true).first(where: { $0.item.id == .pr }))
        XCTAssertEqual(
            vm.resolveSelection(for: prRow, canOpenPullRequest: true),
            .replaceAndNavigate(.pullRequest(
                environmentId: thread.environmentId,
                projectId: "proj-goat",
                repository: "goat-si/goat",
                number: 9,
                host: "github.com",
                threadId: thread.threadId,
                navigationUrl: "https://github.com/goat-si/goat/pull/9"
            ))
        )
        XCTAssertEqual(
            vm.resolveSelection(for: prRow, canOpenPullRequest: false),
            .openExternalURL(try XCTUnwrap(URL(string: "https://github.com/goat-si/goat/pull/9")))
        )

        // Unsupported forge URL stays visible and opens externally; disallowed schemes alert (P15C-03, P10T1-04).
        spy.status = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/ship", isDefaultRef: false,
            hasPrimaryRemote: true, hasUpstream: true, aheadCount: 1,
            pr: ThreadGitPullRequestInfo(number: 9, state: "open", url: "https://example.com/not-a-pr"),
            projectId: "proj-goat"
        )
        await vm.refresh()
        XCTAssertNil(vm.openPullRequestRoute)
        XCTAssertTrue(vm.visibleMenuRows(canOpenPullRequest: true).contains(where: { $0.item.kind == .openPR }))
        let unsupportedRow = try XCTUnwrap(vm.visibleMenuRows(canOpenPullRequest: true).first(where: { $0.item.kind == .openPR }))
        XCTAssertEqual(
            vm.resolveSelection(for: unsupportedRow, canOpenPullRequest: true),
            .openExternalURL(try XCTUnwrap(URL(string: "https://example.com/not-a-pr")))
        )
    }

    // MARK: - GitCommitViewModel (U5-33)

    func testGitCommitViewModelMessageAutoGenSelectionAndFailureRetention() async {
        let feedback = ThreadGitActionFeedbackStore()
        let files = [
            ThreadGitWorkingTreeFile(path: "Sources/A.swift", insertions: 10, deletions: 2),
            ThreadGitWorkingTreeFile(path: "Sources/B.swift", insertions: 4, deletions: 1),
        ]
        let status = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/commit-test", hasWorkingTreeChanges: true,
            workingTreeFiles: files,
            capabilities: ThreadGitCapabilities(gitTextGenerationAvailable: false)
        )
        let spy = SpyGitCoreClient(status: status)
        let vm = GitCommitViewModel(thread: thread, client: spy, feedbackStore: feedback)
        await vm.load()

        XCTAssertEqual(vm.selectionSummaryText, "2 of 2 selected · +14 −3")
        XCTAssertFalse(vm.canCommit)
        vm.commitMessage = "Fix native git commit sheet"
        XCTAssertTrue(vm.canCommit)

        vm.toggleFile("Sources/B.swift")
        XCTAssertEqual(vm.selectionSummaryText, "1 of 2 selected · +10 −2")

        // Failure retains typed message and records banner error.
        spy.forcedError = .rpcFailure(message: "pre-commit hook failed")
        let failed = await vm.submitCommit(featureBranch: false)
        XCTAssertFalse(failed)
        XCTAssertEqual(vm.commitMessage, "Fix native git commit sheet")
        XCTAssertEqual(feedback.failure(for: thread)?.description, "pre-commit hook failed")

        // Retry succeeds with explicit filePaths and trimmed message.
        spy.forcedError = nil
        let succeeded = await vm.submitCommit(featureBranch: false)
        XCTAssertTrue(succeeded)
        XCTAssertNil(feedback.failure(for: thread))
        XCTAssertEqual(spy.actionRequests.last?.commitMessage, "Fix native git commit sheet")
        XCTAssertEqual(spy.actionRequests.last?.filePaths, ["Sources/A.swift"])
        XCTAssertEqual(spy.actionRequests.last?.featureBranch, false)

        // With auto-generation enabled and all files selected, empty message is allowed and filePaths is nil.
        spy.status = ThreadGitStatusSnapshot(
            isRepo: true, refName: "feat/commit-test", hasWorkingTreeChanges: true,
            workingTreeFiles: files,
            capabilities: ThreadGitCapabilities(gitTextGenerationAvailable: true)
        )
        await vm.load()
        vm.toggleSelectAll()
        vm.commitMessage = "   "
        XCTAssertTrue(vm.canCommitOnNewBranch)
        let autoSucceeded = await vm.submitCommit(featureBranch: true)
        XCTAssertTrue(autoSucceeded)
        XCTAssertNil(spy.actionRequests.last?.commitMessage)
        XCTAssertNil(spy.actionRequests.last?.filePaths)
        XCTAssertEqual(spy.actionRequests.last?.featureBranch, true)
    }

    // MARK: - GitBranchesViewModel

    func testGitBranchesViewModelWorktreeOccupancyPaginationAndActions() async {
        let feedback = ThreadGitActionFeedbackStore()
        let status = ThreadGitStatusSnapshot(isRepo: true, refName: "feat/active", worktreePath: "/wt/current")
        let page1 = ThreadGitBranchPage(
            branches: [
                ThreadGitBranchEntry(name: "feat/active", current: true, worktreePath: "/wt/current"),
                ThreadGitBranchEntry(name: "feat/elsewhere", worktreePath: "/wt/other"),
                ThreadGitBranchEntry(name: "origin/main", isRemote: true),
            ],
            nextCursor: "cursor-2"
        )
        let page2 = ThreadGitBranchPage(
            branches: [ThreadGitBranchEntry(name: "main", isDefault: true)],
            nextCursor: nil
        )
        let spy = SpyGitCoreClient(status: status, branchPages: [nil: page1, "cursor-2": page2])
        let vm = GitBranchesViewModel(thread: thread, client: spy, feedbackStore: feedback)
        await vm.load()

        XCTAssertEqual(vm.localBranches.map(\.name), ["feat/active", "feat/elsewhere"])
        XCTAssertEqual(vm.subtitle(for: vm.localBranches[0]), "Checked out in this thread")
        XCTAssertFalse(vm.isBranchDisabled(vm.localBranches[0]))
        XCTAssertEqual(vm.subtitle(for: vm.localBranches[1]), "Checked out in another worktree")
        XCTAssertTrue(vm.isBranchDisabled(vm.localBranches[1]))
        XCTAssertEqual(vm.worktreeBaseBranch, "feat/active")

        await vm.loadMore()
        XCTAssertNil(vm.nextCursor)
        XCTAssertEqual(vm.localBranches.map(\.name), ["feat/active", "feat/elsewhere", "main"])
        XCTAssertEqual(vm.subtitle(for: vm.localBranches[2]), "Default branch")

        vm.newBranchName = "Mobile Polish!"
        let created = await vm.createBranch()
        XCTAssertTrue(created)
        XCTAssertEqual(spy.createdBranches, ["feature/mobile-polish"])
        XCTAssertEqual(vm.newBranchName, "")

        vm.worktreeBranchName = "feature/mobile-thread"
        let wtCreated = await vm.createWorktree()
        XCTAssertTrue(wtCreated)
        XCTAssertEqual(
            spy.createdWorktrees.last,
            ThreadGitCreateWorktreeInput(baseBranch: "feature/mobile-polish", newBranch: "feature/mobile-thread")
        )
        XCTAssertEqual(vm.worktreeBranchName, "")

        let blockedCheckout = await vm.checkoutBranch(vm.localBranches[1])
        XCTAssertFalse(blockedCheckout)
        let okCheckout = await vm.checkoutBranch(vm.localBranches[2])
        XCTAssertTrue(okCheckout)
        XCTAssertEqual(spy.checkedOutBranches, ["main"])
    }

    // MARK: - GitConfirmViewModel

    func testGitConfirmViewModelDefaultAndFeatureBranchFlows() async {
        let feedback = ThreadGitActionFeedbackStore()
        let status = ThreadGitStatusSnapshot(isRepo: true, refName: "main", isDefaultRef: true, aheadCount: 1)
        let branches = ThreadGitBranchPage(branches: [
            ThreadGitBranchEntry(name: "main", current: true, isDefault: true),
            ThreadGitBranchEntry(name: "feature/update"),
        ])
        let spy = SpyGitCoreClient(status: status, branchPages: [nil: branches])

        let pushVM = GitConfirmViewModel(thread: thread, confirmAction: .push, client: spy, feedbackStore: feedback)
        await pushVM.load()
        XCTAssertEqual(pushVM.copy?.title, "Push to default branch?")

        let defaultOutcome = await pushVM.continueOnDefaultBranch()
        XCTAssertNotNil(defaultOutcome)
        XCTAssertEqual(spy.actionRequests.last, ThreadGitActionRequest(action: .push, featureBranch: false))

        let featurePushOutcome = await pushVM.continueOnFeatureBranch()
        XCTAssertNotNil(featurePushOutcome)
        XCTAssertEqual(spy.createdBranches, ["feature/update-2"])
        XCTAssertEqual(spy.actionRequests.last, ThreadGitActionRequest(action: .push, featureBranch: false))

        spy.status = status
        let commitPushVM = GitConfirmViewModel(thread: thread, confirmAction: .commitPush, client: spy, feedbackStore: feedback)
        await commitPushVM.load()
        let featureCommitOutcome = await commitPushVM.continueOnFeatureBranch()
        XCTAssertNotNil(featureCommitOutcome)
        XCTAssertEqual(spy.actionRequests.last, ThreadGitActionRequest(action: .commitPush, featureBranch: true))
    }

    func testGitConfirmFeatureBranchGenerationReadsAllBranchPages() async {
        let feedback = ThreadGitActionFeedbackStore()
        let status = ThreadGitStatusSnapshot(isRepo: true, refName: "main", isDefaultRef: true, aheadCount: 1)
        let page1 = ThreadGitBranchPage(
            branches: [
                ThreadGitBranchEntry(name: "main", current: true, isDefault: true),
                ThreadGitBranchEntry(name: "feature/other"),
            ],
            nextCursor: "page-2"
        )
        let page2 = ThreadGitBranchPage(
            branches: [
                ThreadGitBranchEntry(name: "feature/update"),
                ThreadGitBranchEntry(name: "feature/update-2"),
            ],
            nextCursor: nil
        )
        let spy = SpyGitCoreClient(status: status, branchPages: [nil: page1, "page-2": page2])

        let pushVM = GitConfirmViewModel(thread: thread, confirmAction: .push, client: spy, feedbackStore: feedback)
        await pushVM.load()
        let outcome = await pushVM.continueOnFeatureBranch()
        XCTAssertNotNil(outcome)
        XCTAssertEqual(spy.createdBranches, ["feature/update-3"])
        XCTAssertEqual(spy.actionRequests.last, ThreadGitActionRequest(action: .push, featureBranch: false))
    }

    // MARK: - Fail-Closed Unconfigured Client & Zero Invented Git-Write Copy (U5-32)

    func testUnconfiguredClientFailsClosedAcrossAllGitViewModels() async {
        let client = UnconfiguredGoatCoreClient()
        let feedback = ThreadGitActionFeedbackStore()

        let overview = GitOverviewViewModel(thread: thread, client: client, feedbackStore: feedback)
        await overview.load()
        XCTAssertNil(overview.status)
        XCTAssertNotNil(overview.loadErrorMessage)

        let commit = GitCommitViewModel(thread: thread, client: client, feedbackStore: feedback)
        await commit.load()
        XCTAssertNil(commit.status)
        XCTAssertNotNil(commit.loadErrorMessage)
        XCTAssertFalse(commit.canCommit)

        let branches = GitBranchesViewModel(thread: thread, client: client, feedbackStore: feedback)
        await branches.load()
        XCTAssertNil(branches.status)
        XCTAssertNotNil(branches.loadErrorMessage)
        XCTAssertFalse(branches.canCreateBranch)

        let confirm = GitConfirmViewModel(thread: thread, confirmAction: .push, client: client, feedbackStore: feedback)
        await confirm.load()
        XCTAssertNil(confirm.status)
        XCTAssertNotNil(confirm.loadErrorMessage)
        XCTAssertFalse(confirm.canContinueOnDefaultBranch)
    }

    func testGitFeatureSourcesContainZeroInventedGitWriteStrings() throws {
        let gitSourcesDir = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Git", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: gitSourcesDir, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThanOrEqual(files.count, 10)

        let forbidden = [
            "Git Write",
            "Destructive actions",
            "Discard selected",
            "Stash working tree",
        ]
        for file in files {
            let content = try String(contentsOf: file, encoding: .utf8)
            for phrase in forbidden {
                XCTAssertFalse(
                    content.contains(phrase),
                    "Forbidden invented Git-Write phrase '\(phrase)' found in \(file.lastPathComponent)"
                )
            }
        }
    }
}
