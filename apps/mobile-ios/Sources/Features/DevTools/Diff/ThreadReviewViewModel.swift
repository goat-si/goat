import CoreGraphics
import Foundation
import Observation

@MainActor
@Observable
public final class ThreadReviewViewModel {
    public let thread: GoatThreadRef
    public let client: any GoatCoreClientProtocol
    public let preferences: SettingsPreferences
    public let reviewSelection: ThreadReviewSelection
    public let selectionStore: ThreadReviewSelectionStore
    public let commentStore: ThreadReviewCommentSelectionStore
    public let feedbackStore: ThreadGitActionFeedbackStore
    public let sheetID: Int
    let hunkActions: ThreadReviewHunkActionModel
    let contextModel: ThreadReviewContextModel

    public private(set) var storedSectionID: String?
    public internal(set) var sections: [ThreadReviewSectionPayload] = []
    public private(set) var gitStatus: ThreadGitStatusSnapshot?
    public private(set) var mergeBackAvailable: Bool = false
    public private(set) var mergeBackTarget: ThreadMergeBackTarget?
    public internal(set) var pendingReviewCommentCount: Int = 0
    public private(set) var isEnvironmentConnected: Bool = true
    public private(set) var environmentLabel: String = "Environment"
    public private(set) var isLoading: Bool = false
    public private(set) var isRefreshing: Bool = false
    public private(set) var isRunningGitAction: Bool = false
    public private(set) var hasLoadedOnce: Bool = false
    public private(set) var errorMessage: String?
    /// Why the staged changes are missing from the section menu, when reading them failed.
    public private(set) var stagedErrorMessage: String?
    /// Why the branch changes are missing from the section menu, when reading them failed.
    public internal(set) var branchErrorMessage: String?
    public internal(set) var loadingSectionIDs: Set<String> = []
    public internal(set) var sectionErrors: [String: String] = [:]
    /// Files whose patch is being read, and why the last try failed, by section and path.
    var loadingFilePaths: [String: Set<String>] = [:]
    var fileErrors: [String: [String: String]] = [:]
    public internal(set) var savedComments: [ReviewInlineComment] = []
    var pendingTurns: [ThreadReviewTurnRef] = []
    /// Grows whenever a section's content is replaced. An answer for older content is dropped.
    @ObservationIgnored var sectionGenerations: [String: Int] = [:]
    @ObservationIgnored var hasReadBranch = false
    @ObservationIgnored private var parsedSection: (section: ThreadReviewSectionPayload, parsed: ReviewParsedDiff)?
    @ObservationIgnored private var startedReads = 0
    @ObservationIgnored private var shownRead = 0
    @ObservationIgnored private var runningReads = 0

    public var selectedFileID: String?
    public var isChangedFilesPresented: Bool = false
    public var alertTitle: String?
    public var alertMessage: String?
    public var isAlertPresented: Bool = false

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences = .app,
        reviewSelection: ThreadReviewSelection = .shared,
        selectionStore: ThreadReviewSelectionStore = .shared,
        commentStore: ThreadReviewCommentSelectionStore = .shared,
        feedbackStore: ThreadGitActionFeedbackStore = .shared
    ) {
        self.thread = thread
        self.client = client
        self.preferences = preferences
        self.reviewSelection = reviewSelection
        self.selectionStore = selectionStore
        self.commentStore = commentStore
        self.feedbackStore = feedbackStore
        self.sheetID = commentStore.nextSheetID()
        self.hunkActions = ThreadReviewHunkActionModel(thread: thread, client: client)
        self.contextModel = ThreadReviewContextModel(thread: thread, client: client)
        self.storedSectionID = reviewSelection.selectedSectionID(for: thread)
    }

    // MARK: - Derived State

    public var selectedSectionID: String? {
        ThreadReviewSelectionStore.resolveSectionID(storedSectionID: namedSectionID, sections: sections)
    }

    public var selectedSection: ThreadReviewSectionPayload? {
        guard let id = selectedSectionID else { return nil }
        return sections.first { $0.id == id }
    }

    public var sectionMenu: ReviewSectionMenu {
        ReviewSectionMenu.build(from: sections)
    }

    public var hideTestFiles: Bool {
        preferences.document.resolvedPullRequestHideTestFiles
    }

    public var wordWrap: Bool {
        preferences.document.resolvedCodeWordBreak
    }

    public var codeFontSize: CGFloat {
        CGFloat(preferences.document.resolvedCodeFontSize)
    }

    public var parsedDiff: ReviewParsedDiff {
        guard let section = selectedSection else { return .empty }
        if let parsedSection, parsedSection.section == section { return parsedSection.parsed }
        let parsed = ReviewDiffParser.parse(diff: section.diff, section: section)
        parsedSection = (section, parsed)
        return parsed
    }

    public var visibleParsedDiff: ReviewParsedDiff {
        guard case .files(let files, _, _, _, let notice) = parsedDiff, hideTestFiles else {
            return parsedDiff
        }
        let filtered = files.filter { !ReviewChangedFileClassifier.isTestFile($0.path) }
        let additions = filtered.reduce(0) { $0 + $1.additions }
        let deletions = filtered.reduce(0) { $0 + $1.deletions }
        return .files(
            files: filtered,
            fileCount: filtered.count,
            additions: additions,
            deletions: deletions,
            notice: notice
        )
    }

    public var visibleFiles: [ReviewRenderableFile] {
        visibleParsedDiff.files
    }

    public var hiddenTestFileCount: Int {
        guard hideTestFiles else { return 0 }
        return parsedDiff.files.reduce(0) { total, file in
            total + (ReviewChangedFileClassifier.isTestFile(file.path) ? 1 : 0)
        }
    }

    public var allFilesHidden: Bool {
        visibleFiles.isEmpty && hiddenTestFileCount > 0
    }

    public var showConnectionNotice: Bool {
        hasLoadedOnce && !isEnvironmentConnected && selectedSection?.diff == nil
    }

    public var showSectionToolbar: Bool {
        !showConnectionNotice || sections.contains(where: { $0.diff != nil })
    }

    /// Matches RN `ReviewSheet.tsx:710` (`panes.supportsAuxiliaryPane && showChangedFilesPane`):
    /// the Changed files toggle only exists when an auxiliary pane is supported (never compact iPhone).
    public func showsChangedFilesToggle(supportsAuxiliaryPane: Bool) -> Bool {
        supportsAuxiliaryPane && !showConnectionNotice && selectedSection != nil && !visibleFiles.isEmpty
    }

    public var headerTitle: String {
        selectedSection?.title ?? "Review changes"
    }

    public var headerSubtitle: String {
        var parts: [String] = []
        if case .files(_, _, let additions, let deletions, _) = visibleParsedDiff {
            parts.append("+\(ThreadGitActionsLogic.formatDiffCount(additions))")
            parts.append("-\(ThreadGitActionsLogic.formatDiffCount(deletions))")
        } else if let sectionFiles = selectedSection?.files {
            let visibleStats = hideTestFiles
                ? sectionFiles.filter { !ReviewChangedFileClassifier.isTestFile($0.path) }
                : sectionFiles
            let additions = visibleStats.reduce(0) { $0 + $1.additions }
            let deletions = visibleStats.reduce(0) { $0 + $1.deletions }
            parts.append("+\(ThreadGitActionsLogic.formatDiffCount(additions))")
            parts.append("-\(ThreadGitActionsLogic.formatDiffCount(deletions))")
        } else if selectedSection?.kind == .workingTree, case .empty = visibleParsedDiff {
            parts.append("+0")
            parts.append("-0")
        }
        if pendingReviewCommentCount > 0 {
            let suffix = pendingReviewCommentCount == 1 ? "" : "s"
            parts.append("\(pendingReviewCommentCount) comment\(suffix)")
        }
        return parts.joined(separator: " · ")
    }

    public var commentScope: ReviewCommentSelectionScope? {
        guard let section = selectedSection else { return nil }
        return ReviewCommentSelectionScope(
            sheetID: sheetID,
            thread: thread,
            sectionID: section.id,
            contentKey: section.diffHash ?? contentKey(of: section)
        )
    }

    public var activeCommentTarget: ReviewCommentTarget? {
        commentStore.target(in: commentScope)
    }

    public var pendingCommentRange: PendingReviewCommentRange? {
        commentStore.pending(in: commentScope)
    }

    public var hasRangeTarget: Bool {
        activeCommentTarget?.isRange == true
    }

    public var selectionActionTitle: String? {
        if let target = activeCommentTarget, target.isRange {
            return "Comment on \(ReviewCommentFormatter.formatSelectedRangeLabel(target))"
        }
        if pendingCommentRange != nil {
            return "Select range end"
        }
        return nil
    }

    public var canOpenRangeComment: Bool {
        hasRangeTarget
    }

    public var selectedLineIDs: Set<String> {
        if let target = activeCommentTarget, target.isRange {
            return Set(target.selectedLines.map(\.id))
        }
        if let pending = pendingCommentRange {
            return [pending.rowId]
        }
        return []
    }

    public var isGitRepo: Bool {
        gitStatus?.isRepo ?? true
    }

    public var canMergeBack: Bool {
        mergeBackAvailable
            && mergeBackTarget != nil
            && (client is any GoatThreadOpsControlClientProtocol)
            && (gitStatus?.capabilities.canCreateWorktree ?? true)
            && !isRunningGitAction
    }

    public func showsGitControlsMenu(
        canOpenPullRequest: Bool,
        canOpenGitConfirm: Bool,
        canOpenGitOverview: Bool
    ) -> Bool {
        ThreadGitChromeBridge.hasActionableGitMenuEntry(
            isRepo: isGitRepo,
            quickActionDisabled: quickGitAction.disabled,
            canOpenQuickAction: showsQuickGitAction(
                canOpenPullRequest: canOpenPullRequest,
                canOpenGitConfirm: canOpenGitConfirm
            ),
            canOpenReview: true,
            canOpenGitOverview: canOpenGitOverview,
            mergeBackAvailable: mergeBackAvailable,
            canMergeBack: canMergeBack
        )
    }

    public var quickGitAction: GitSheetQuickAction {
        guard isGitRepo else {
            return GitSheetQuickAction(
                label: "Git unavailable",
                disabled: true,
                kind: .showHint,
                hint: "This workspace is not a git repository."
            )
        }
        var action = ThreadGitActionsLogic.resolveQuickAction(
            status: gitStatus,
            isBusy: isRunningGitAction,
            isDefaultBranch: gitStatus?.isDefaultRef ?? false,
            hasOriginRemote: gitStatus?.hasPrimaryRemote ?? false
        )
        if action.kind == .runPull && gitStatus?.capabilities.gitPullSupported != true {
            action = GitSheetQuickAction(
                label: action.label,
                disabled: true,
                kind: action.kind,
                action: action.action,
                hint: ThreadGitActionsLogic.pullUnavailableHint
            )
        }
        if (action.kind == .runPull || action.kind == .runAction),
           gitStatus?.capabilities.canWriteSourceControl == false {
            action = GitSheetQuickAction(
                label: action.label,
                disabled: true,
                kind: action.kind,
                action: action.action,
                hint: ThreadGitActionsLogic.readOnlySourceControlReason
            )
        }
        return action
    }

    public var openPullRequestRoute: GoatRoute? {
        ThreadGitPullRequestRouting.route(
            thread: thread,
            status: gitStatus,
            projectIdOverride: resolvedProjectId
        )
    }

    public func openPullRequestDestination(canOpenInApp: Bool) -> ThreadGitPullRequestDestination? {
        ThreadGitPullRequestRouting.destination(
            thread: thread, status: gitStatus, projectIdOverride: resolvedProjectId, canOpenInApp: canOpenInApp
        )
    }

    private var fallbackProjectId: String?

    private var resolvedProjectId: String? {
        [gitStatus?.pr?.projectId, gitStatus?.projectId, fallbackProjectId]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
    }

    /// Keeps `View PR` visible for in-app or allowed external URLs (`P15C-03`, `P10T1-04`), and hides
    /// default-branch confirm actions when `.gitConfirm` is unregistered (`P7T2a-06`).
    public func showsQuickGitAction(
        canOpenPullRequest: Bool,
        canOpenGitConfirm: Bool = true
    ) -> Bool {
        let quick = quickGitAction
        if quick.kind == .openPR {
            return openPullRequestDestination(canOpenInApp: canOpenPullRequest) != nil
        }
        if !quick.disabled,
           quick.kind == .runAction,
           let action = quick.action,
           let isDefault = gitStatus?.isDefaultRef,
           ThreadGitActionsLogic.requiresDefaultBranchConfirmation(action: action, isDefaultBranch: isDefault) {
            return canOpenGitConfirm
        }
        return true
    }

    public var gitBranchLabel: String {
        ThreadGitMenuLogic.compactMenuBranchLabel(gitStatus?.refName ?? "Detached HEAD")
    }

    public var gitStatusSummary: String {
        guard let status = gitStatus else { return "Checking status" }
        guard status.isRepo else { return "Not a repo" }
        var parts: [String] = []
        if status.hasWorkingTreeChanges {
            parts.append("\(status.workingTreeFiles.count) changed")
        } else if status.aheadCount == 0 && status.behindCount == 0 {
            parts.append("Clean")
        }
        if status.aheadCount > 0 { parts.append("\(status.aheadCount) ahead") }
        if status.behindCount > 0 { parts.append("\(status.behindCount) behind") }
        if status.pr?.state == "open", let number = status.pr?.number {
            let term = ThreadGitActionsLogic.changeRequestTerminology(for: status)
            parts.append("\(term.shortLabel) #\(number)")
        }
        return parts.joined(separator: " · ")
    }

    // MARK: - Loading & Refreshing

    private var scopedThreadID: String {
        HostScopedThreadID.parse(thread.threadId) != nil
            ? thread.threadId
            : HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId)
    }

    public func load() async {
        storedSectionID = reviewSelection.selectedSectionID(for: thread)
        if !hasLoadedOnce {
            isLoading = true
        }
        errorMessage = nil
        defer { isLoading = false }
        await fetchSnapshot()
    }

    public func refresh() async {
        storedSectionID = reviewSelection.selectedSectionID(for: thread)
        isRefreshing = true
        errorMessage = nil
        defer { isRefreshing = false }
        await fetchSnapshot()
    }

    /// Reads overlap (opening, pull to refresh, after a hunk action). One that started earlier never replaces
    /// what a later one already showed.
    private func fetchSnapshot() async {
        startedReads += 1
        let read = startedReads
        runningReads += 1
        defer { runningReads -= 1 }
        do {
            let snapshot = try await client.loadThreadReview(thread: thread)
            guard !Task.isCancelled, read >= shownRead else { return }
            shownRead = read
            pendingTurns = snapshot.pendingTurns
            // The other scopes are further reads, so the rest shows first and their last diffs stay meanwhile.
            showSections(compose(snapshot, branch: branchWhileReading(snapshot), staged: stagedSection))
            gitStatus = snapshot.gitStatus
            reloadSavedComments()
            pendingReviewCommentCount = max(snapshot.pendingReviewCommentCount, savedComments.count)
            isEnvironmentConnected = snapshot.isEnvironmentConnected
            environmentLabel = snapshot.environmentLabel
            hasLoadedOnce = true
            errorMessage = nil
            // The section on screen is read first.
            await loadSelectedTurn(again: true)
            guard !Task.isCancelled, read >= shownRead else { return }
            let readsBranchFirst = selectedSectionID == ThreadReviewSectionPayload.changesID
            if readsBranchFirst {
                guard await showBranch(snapshot, isCurrent: { read >= self.shownRead }) else { return }
            }
            let (staged, stagedError) = await fetchStagedSection()
            guard !Task.isCancelled, read >= shownRead else { return }
            stagedErrorMessage = stagedError
            showSections(compose(snapshot, branch: shownBranch, staged: staged))
            if let stagedErrorMessage, storedSectionID == LiveGoatCoreClient.stagedReviewSectionID {
                errorMessage = stagedErrorMessage
            }
            if !readsBranchFirst {
                guard await showBranch(snapshot, isCurrent: { read >= self.shownRead }) else { return }
            }
            await loadSelectedTurn()
            guard !Task.isCancelled, read >= shownRead else { return }
            if let chrome = try? await client.loadThreadChrome(threadID: scopedThreadID) {
                guard !Task.isCancelled, read >= shownRead else { return }
                if resolvedProjectId == nil,
                   let chromeProjectId = chrome.projectId?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !chromeProjectId.isEmpty {
                    fallbackProjectId = chromeProjectId
                }
                mergeBackAvailable = chrome.mergeBackAvailable
                mergeBackTarget = chrome.mergeBackTarget
            } else if read >= shownRead {
                mergeBackAvailable = false
                mergeBackTarget = nil
            }
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled, read >= shownRead else { return }
            hasLoadedOnce = true
            errorMessage = error.localizedDescription
        }
    }

    /// The client lets equal reads share one request. A read that was running during the change may answer with the
    /// files from before it, so the review is read once more after that one ends.
    private func readAfterChange() async {
        let overlapsAnotherRead = runningReads > 0
        await fetchSnapshot()
        if overlapsAnotherRead { await fetchSnapshot() }
    }

    func showSections(_ next: [ThreadReviewSectionPayload]) {
        guard next != sections else { return }
        contextModel.reset()
        let old = Dictionary(sections.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        sections = next
        for section in next {
            if old[section.id] != section { contentChanged(section.id) }
            syncDiff(section)
        }
    }

    /// Without the staged changes the other sections still work, so a failure is only named.
    private func fetchStagedSection() async -> (section: ThreadReviewSectionPayload?, error: String?) {
        guard let diffClient = client as? any GoatThreadReviewDiffClientProtocol else { return (nil, nil) }
        do {
            return (try await diffClient.loadStagedReviewSection(thread: thread, onlyPath: nil), nil)
        } catch {
            return (nil, "\(ThreadReviewHunkL10n.stagedUnavailable()): \(error.localizedDescription)")
        }
    }

    // MARK: - Hunk Actions & Diff Context

    public var stagedSection: ThreadReviewSectionPayload? {
        sections.first { $0.kind == .staged }
    }

    func hunkRequests(for file: ReviewRenderableFile) -> [String: [ThreadReviewHunkRequest]] {
        guard let section = selectedSection else { return [:] }
        return hunkActions.requests(
            for: file, in: section, canWrite: gitStatus?.capabilities.canWriteSourceControl == true
        )
    }

    func chooseHunkAction(_ request: ThreadReviewHunkRequest) async {
        await hunkActions.choose(request) { await self.readAfterChange() }
    }

    func confirmRevert(_ request: ThreadReviewHunkRequest) async {
        await hunkActions.confirmRevert(request) { await self.readAfterChange() }
    }

    func undoHunkAction() async {
        await hunkActions.undo { await self.readAfterChange() }
    }

    func contextGaps(for file: ReviewRenderableFile) -> [ThreadReviewContextGap] {
        guard let section = selectedSection else { return [] }
        return contextModel.gaps(for: file, raw: hunkActions.patchIndex(for: section)?.rawFile(for: file), section: section)
    }

    func expandContext(_ gap: ThreadReviewContextGap, edge: ThreadReviewContextModel.Edge, file: ReviewRenderableFile) async {
        guard let section = selectedSection,
              let raw = hunkActions.patchIndex(for: section)?.rawFile(for: file) else { return }
        await contextModel.expand(gap, edge: edge, file: file, raw: raw, section: section)
    }

    // MARK: - Section, Filter & File Selection

    public func selectSection(_ id: String) {
        storedSectionID = id
        reviewSelection.select(sectionID: id, for: thread)
        selectionStore.selectSection(thread: thread, sectionId: id)
        selectedFileID = nil
        commentStore.clear()
        Task { await loadSelectedTurn() }
    }

    public func toggleHideTestFiles() {
        let next = !hideTestFiles
        preferences.update { $0.pullRequestHideTestFiles = next }
        if next, let current = selectedFileID, !visibleFiles.contains(where: { $0.id == current }) {
            selectedFileID = nil
        }
    }

    public func showAllFiles() {
        preferences.update { $0.pullRequestHideTestFiles = false }
    }

    public func isFileExpanded(_ fileID: String) -> Bool {
        guard let sectionID = selectedSection?.id else { return true }
        return !selectionStore.isFileCollapsed(fileID, thread: thread, sectionID: sectionID)
    }

    public func toggleFileExpanded(_ fileID: String) {
        guard let sectionID = selectedSection?.id else { return }
        selectionStore.toggleFileCollapsed(fileID, thread: thread, sectionID: sectionID)
    }

    public func isFileViewed(_ fileID: String) -> Bool {
        guard let sectionID = selectedSection?.id else { return false }
        return selectionStore.isFileViewed(fileID, thread: thread, sectionID: sectionID)
    }

    public func toggleFileViewed(_ fileID: String) {
        guard let sectionID = selectedSection?.id else { return }
        selectionStore.toggleFileViewed(fileID, thread: thread, sectionID: sectionID)
    }

    /// RN `handleReturnToThread` (`ReviewSheet.tsx:686-695`): pops when a route sits underneath,
    /// otherwise selects the thread in split view.
    public func returnToThread(navigator: GoatNavigator?) {
        guard let navigator else { return }
        if !navigator.presentations.isEmpty || navigator.path.count > 1 {
            navigator.goBack()
            return
        }
        if navigator.usesColumns {
            let threadRoute = GoatRoute.thread(.existing(thread))
            if navigator.registry.canDraw(threadRoute) {
                navigator.selectDetail(threadRoute)
                return
            }
        }
        navigator.goBack()
    }

    public func isLargeDiffRevealed(_ fileID: String) -> Bool {
        selectionStore.isLargeFileRevealed(fileID)
    }

    public func revealLargeDiff(_ fileID: String) {
        selectionStore.revealLargeFile(fileID)
    }

    public func selectFile(_ fileID: String?) {
        commentStore.clear()
        guard let fileID, selectedFileID != fileID else {
            selectedFileID = nil
            return
        }
        selectedFileID = fileID
        if let sectionID = selectedSection?.id,
           selectionStore.isFileCollapsed(fileID, thread: thread, sectionID: sectionID) {
            selectionStore.setFileCollapsed(fileID, collapsed: false, thread: thread, sectionID: sectionID)
        }
    }

    // MARK: - Line Tap & Range Selection (U5-03)

    /// Returns `true` when the tap selects a single line and the screen should present `.threadReviewComment`.
    @discardableResult
    public func tapLine(file: ReviewRenderableFile, lineIndex: Int) -> Bool {
        guard let section = selectedSection,
              let scope = commentScope,
              file.lineRows.indices.contains(lineIndex)
        else { return false }

        if let pending = commentStore.pending(in: scope), pending.filePath == file.path {
            let target = ReviewCommentFormatter.buildTarget(
                sectionId: section.id,
                sectionTitle: section.title,
                filePath: file.path,
                lines: file.lineRows,
                anchorIndex: pending.lineIndex,
                lineIndex: lineIndex
            )
            commentStore.completeRange(scope: scope, target: target)
            return false
        }

        let target = ReviewCommentTarget(
            sectionId: section.id,
            sectionTitle: section.title,
            filePath: file.path,
            lines: file.lineRows,
            startIndex: lineIndex,
            endIndex: lineIndex
        )
        commentStore.setTarget(scope: scope, target: target)
        return true
    }

    public func longPressLine(file: ReviewRenderableFile, lineIndex: Int) {
        guard let section = selectedSection,
              let scope = commentScope,
              file.lineRows.indices.contains(lineIndex)
        else { return }

        let row = file.lineRows[lineIndex]
        commentStore.startRange(
            scope: scope,
            pending: PendingReviewCommentRange(
                sectionId: section.id,
                sectionTitle: section.title,
                filePath: file.path,
                lines: file.lineRows,
                lineIndex: lineIndex,
                rowId: row.id
            )
        )
    }

    public func clearCommentSelection() {
        commentStore.clear()
    }

    // MARK: - Git Quick Action

    func reportSectionError(_ message: String?) {
        errorMessage = message
    }

    /// Reports an OS `openURL` refusal or unopenable PR URL using RN's exact alert copy
    /// (`GitOverviewSheet.tsx:179-181`, `P17B-09`).
    public func reportOpenPRFailed() {
        let terminology = ThreadGitActionsLogic.changeRequestTerminology(for: gitStatus)
        alertTitle = "Unable to open \(terminology.shortLabel)"
        alertMessage = "The \(terminology.singular) could not be opened."
        isAlertPresented = true
    }

    public func runMergeBack() async {
        guard canMergeBack,
              let target = mergeBackTarget,
              let opsClient = client as? any GoatThreadOpsControlClientProtocol else { return }
        isRunningGitAction = true
        let token = feedbackStore.beginRunning(label: "Merging back changes", for: thread)
        defer { isRunningGitAction = false }
        do {
            let result = try await opsClient.mergeBackThread(
                threadID: scopedThreadID,
                targetThreadID: target.targetThreadID,
                runID: target.runID
            )
            feedbackStore.recordSuccess(
                title: result.accepted ? "Merged back to origin thread" : "Merge back queued",
                description: nil,
                prUrl: nil,
                for: thread,
                actionToken: token
            )
            await fetchSnapshot()
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
        }
    }

    public func runQuickGitAction(
        navigator: GoatNavigator?,
        openExternalURL: (@MainActor (URL) -> Void)? = nil
    ) async {
        let quick = quickGitAction
        guard !quick.disabled else { return }

        switch quick.kind {
        case .showHint:
            return
        case .openPR:
            let canOpenInApp = ThreadGitPullRequestRouting.canOpen(route: openPullRequestRoute, navigator: navigator)
            switch openPullRequestDestination(canOpenInApp: canOpenInApp) {
            case .inApp(let route):
                navigator?.navigate(route)
            case .externalBrowser(let url):
                if let openExternalURL { openExternalURL(url) } else { reportOpenPRFailed() }
            case nil:
                reportOpenPRFailed()
            }
        case .runPull:
            guard gitStatus?.capabilities.canWriteSourceControl == true else {
                feedbackStore.recordFailure(
                    title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                    description: ThreadGitActionsLogic.readOnlySourceControlReason, for: thread
                )
                return
            }
            guard gitStatus?.capabilities.gitPullSupported == true else {
                feedbackStore.recordFailure(
                    title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                    description: ThreadGitActionsLogic.pullUnavailableHint, for: thread
                )
                return
            }
            isRunningGitAction = true
            defer { isRunningGitAction = false }
            if let outcome = await feedbackStore.runTrackedPull(client: client, thread: thread) {
                gitStatus = outcome.updatedStatus
            }
        case .runAction:
            guard let action = quick.action else { return }
            let isDefault = gitStatus?.isDefaultRef ?? false
            if ThreadGitActionsLogic.requiresDefaultBranchConfirmation(action: action, isDefaultBranch: isDefault),
               let confirmAction = action.confirmAction {
                if let navigator, navigator.canOpen(.gitConfirm) {
                    navigator.navigate(.gitConfirm(thread, confirmAction: confirmAction))
                }
                return
            }
            isRunningGitAction = true
            defer { isRunningGitAction = false }
            if let outcome = await feedbackStore.runTrackedAction(
                client: client,
                thread: thread,
                input: ThreadGitActionRequest(action: action)
            ) {
                gitStatus = outcome.updatedStatus
            }
        }
    }
}
