import Foundation
import Observation

/// Navigation / side-effect resolution when tapping a dynamic Git action row in `GitOverviewSheetView`.
public enum GitOverviewMenuSelection: Equatable, Sendable {
    case none
    case navigate(GoatRoute)
    case replaceAndNavigate(GoatRoute)
    case openExternalURL(URL)
    case dismissAndRunAction(ThreadGitActionRequest)
    case composePullRequest
    case showAlert(title: String, message: String)
}

/// ViewModel for `GitOverviewSheetView` (RN `GitOverviewSheet.tsx`).
@MainActor
@Observable
public final class GitOverviewViewModel {
    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore

    public private(set) var status: ThreadGitStatusSnapshot?
    private var fallbackProjectId: String?
    /// Checks, review, author, stack and time of the linked pull requests, once the host answered with them.
    private var linkDetails: [ThreadLinkedPullRequestRecord] = []
    public private(set) var isLoading = false
    public private(set) var isRefreshing = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?
    public private(set) var connectionErrorMessage: String?
    public private(set) var allowsLoadRetry = true

    public var alertTitle: String?
    public var alertMessage: String?
    public var isAlertPresented = false

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        feedbackStore: ThreadGitActionFeedbackStore = .shared,
        initialStatus: ThreadGitStatusSnapshot? = nil
    ) {
        self.thread = thread
        self.client = client
        self.feedbackStore = feedbackStore
        self.status = initialStatus
    }

    public var currentBranchLabel: String {
        localizedCurrentBranchLabel()
    }

    public func localizedCurrentBranchLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        status?.refName ?? GitL10n.detachedHead(locale: locale)
    }

    public var statusSummary: String {
        localizedStatusSummary()
    }

    public func localizedStatusSummary(locale: Locale = GoatL10n.activeLocale) -> String {
        ThreadGitActionsLogic.statusSummary(status, locale: locale)
    }

    public var isRepo: Bool {
        status?.isRepo ?? true
    }

    public var behindCount: Int {
        status?.behindCount ?? 0
    }

    public var shouldShowPullLatest: Bool {
        behindCount > 0
    }

    public var canWriteSourceControl: Bool {
        status?.capabilities.canWriteSourceControl ?? false
    }

    public var canManageBranchRefs: Bool {
        status?.capabilities.canManageBranchRefs ?? false
    }

    public var branchesDescription: String {
        localizedBranchesDescription()
    }

    public func localizedBranchesDescription(locale: Locale = GoatL10n.activeLocale) -> String {
        canManageBranchRefs
            ? GitL10n.branchesManageDescription(locale: locale)
            : GitL10n.branchesViewDescription(locale: locale)
    }

    public var terminology: ChangeRequestTerminology {
        ThreadGitActionsLogic.changeRequestTerminology(for: status)
    }

    public var menuRows: [ThreadGitSheetMenuRow] {
        localizedMenuRows()
    }

    public func localizedMenuRows(locale: Locale = GoatL10n.activeLocale) -> [ThreadGitSheetMenuRow] {
        ThreadGitActionsLogic.buildSheetMenuRows(status: status, isBusy: isBusy, locale: locale)
    }

    public var canPublish: Bool { ThreadGitActionsLogic.canPublish(status) }

    func makePublishModel() -> GitPublishViewModel {
        GitPublishViewModel(thread: thread, client: client, folder: worktreePath, feedbackStore: feedbackStore)
    }

    public var openPullRequestRoute: GoatRoute? {
        ThreadGitPullRequestRouting.route(
            thread: thread,
            status: status,
            projectIdOverride: resolvedProjectId(preferring: nil)
        )
    }

    /// Resolves the branch's open PR destination: in-app `.pullRequest` when parseable and openable,
    /// else fail-closed external browser URL (RN `GitOverviewSheet.tsx:173-182`, `useOpenPullRequest.ts:26-42`).
    public func openPullRequestDestination(canOpenInApp: Bool) -> ThreadGitPullRequestDestination? {
        ThreadGitPullRequestRouting.destination(
            thread: thread,
            status: status,
            projectIdOverride: resolvedProjectId(preferring: nil),
            canOpenInApp: canOpenInApp
        )
    }

    /// Keeps `View PR` visible whenever the branch has an open PR (matching RN `GitOverviewSheet.tsx:151-167,
    /// 290-299`, `P15C-03`, `P10T1-04`), opening in-app when available and falling back to the browser otherwise.
    public func visibleMenuRows(
        canOpenPullRequest: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> [ThreadGitSheetMenuRow] {
        _ = canOpenPullRequest
        return localizedMenuRows(locale: locale)
    }

    public var pullLatestRow: ThreadGitPullLatestRow? {
        localizedPullLatestRow()
    }

    public func localizedPullLatestRow(locale: Locale = GoatL10n.activeLocale) -> ThreadGitPullLatestRow? {
        guard behindCount > 0 else { return nil }
        return ThreadGitActionsLogic.pullLatestRow(
            behindCount: behindCount,
            canWriteSourceControl: canWriteSourceControl,
            busy: isBusy,
            isRepo: isRepo,
            gitPullSupported: status?.capabilities.gitPullSupported ?? false,
            locale: locale
        )
    }

    public var worktreePath: String? {
        guard let raw = status?.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty else {
            return nil
        }
        return raw
    }

    public var canLinkPullRequests: Bool {
        status?.capabilities.canLinkPullRequests == true
    }

    public var canWatchPullRequests: Bool {
        status?.capabilities.canWatchPullRequests == true
    }

    /// Open linked PRs first, then merged/closed (matches RN `LinkedPullRequestList.tsx:42-44`).
    public var linkedPullRequests: [ThreadGitLinkedPullRequest] {
        guard let known = status?.linkedPullRequests, !known.isEmpty else { return [] }
        let links = ThreadGitLinkedPullRequest.adding(linkDetails, to: known)
        let open = links.filter(\.isOpen)
        let done = links.filter { !$0.isOpen }
        return open + done
    }

    public func resolveLinkedPullRequestRoute(_ link: ThreadGitLinkedPullRequest) -> GoatRoute? {
        ThreadGitPullRequestRouting.route(
            thread: thread,
            status: status,
            urlOverride: link.url,
            projectIdOverride: resolvedProjectId(preferring: link.projectId)
        )
    }

    /// Resolves a linked PR row tap to in-app `.pullRequest` or fail-closed external browser URL
    /// (RN `LinkedPullRequestList.tsx:85-95`, `useOpenPullRequest.ts:26-42`, `P15C-03`, `P10T1-04`).
    public func resolveLinkedPullRequestDestination(
        _ link: ThreadGitLinkedPullRequest,
        canOpenInApp: Bool
    ) -> ThreadGitPullRequestDestination? {
        ThreadGitPullRequestRouting.destination(
            thread: thread,
            status: status,
            urlOverride: link.url,
            projectIdOverride: resolvedProjectId(preferring: link.projectId),
            canOpenInApp: canOpenInApp
        )
    }

    private func resolvedProjectId(preferring override: String?) -> String? {
        for candidate in [override, status?.pr?.projectId, status?.projectId, fallbackProjectId] {
            if let trimmed = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
                return trimmed
            }
        }
        return nil
    }

    private func resolveFallbackProjectIdIfNeeded() async {
        guard resolvedProjectId(preferring: nil) == nil else { return }
        if let chromeProjectId = try? await client.loadThreadChrome(threadID: thread.threadId).projectId?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !chromeProjectId.isEmpty {
            fallbackProjectId = chromeProjectId
        }
    }

    public func load() async {
        if status == nil {
            isLoading = true
        }
        loadErrorMessage = nil
        allowsLoadRetry = true
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
            connectionErrorMessage = nil
            allowsLoadRetry = true
            await resolveFallbackProjectIdIfNeeded()
            await loadLinkDetails()
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoading = false
    }

    public func refresh() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }
        let refreshToken = feedbackStore.isRunning(for: thread)
            ? nil
            : feedbackStore.beginRunning(label: GitL10n.refreshingSourceControlStatus(), for: thread)
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
            connectionErrorMessage = nil
            allowsLoadRetry = true
            await resolveFallbackProjectIdIfNeeded()
            await loadLinkDetails()
            feedbackStore.recordStatusChange(for: thread)
            if let refreshToken {
                feedbackStore.dismissIfCurrent(for: thread, actionToken: refreshToken)
            }
        } catch is CancellationError {
            if let refreshToken {
                feedbackStore.dismissIfCurrent(for: thread, actionToken: refreshToken)
            }
            return
        } catch {
            if let refreshToken {
                feedbackStore.dismissIfCurrent(for: thread, actionToken: refreshToken)
            }
            if status == nil {
                loadErrorMessage = error.localizedDescription
                allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
            } else {
                connectionErrorMessage = error.localizedDescription
            }
        }
    }

    /// The rows work without the details, so a failed read keeps what is there.
    private func loadLinkDetails() async {
        guard status?.linkedPullRequests.isEmpty == false,
              let details = try? await client.loadThreadLinkedPullRequests(thread: thread) else { return }
        linkDetails = details
    }

    public func dismissConnectionError() {
        connectionErrorMessage = nil
    }

    /// Resolves a menu row tap into its RN-aligned navigation, external browser fallback, alert, or
    /// background action effect (`GitOverviewSheet.tsx:173-182`, `useOpenPullRequest.ts:26-42`, `P15C-03`, `P10T1-04`).
    public func resolveSelection(
        for row: ThreadGitSheetMenuRow,
        canOpenPullRequest: Bool = false
    ) -> GitOverviewMenuSelection {
        guard !row.item.disabled else { return .none }

        if row.item.kind == .openPR {
            guard status?.pr?.state == "open",
                  let rawURL = status?.pr?.url,
                  !rawURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                return .showAlert(
                    title: GitL10n.noOpenPRTitle(terminology.shortLabel),
                    message: GitL10n.noOpenPRMessage(terminology.singular)
                )
            }
            switch openPullRequestDestination(canOpenInApp: canOpenPullRequest) {
            case .inApp(let route):
                return .replaceAndNavigate(route)
            case .externalBrowser(let url):
                return .openExternalURL(url)
            case nil:
                return .showAlert(
                    title: GitL10n.unableToOpenPRTitle(terminology.shortLabel),
                    message: GitL10n.unableToOpenPRMessage(terminology.singular)
                )
            }
        }

        guard canWriteSourceControl else { return .none }

        switch row.item.dialogAction {
        case .commit:
            return .navigate(.gitCommit(thread))
        case .push:
            return resolveStackedAction(.push, confirmAction: .push)
        case .createPR:
            let selection = resolveStackedAction(.createPR, confirmAction: .createPR)
            if case .dismissAndRunAction = selection { return .composePullRequest }
            return selection
        case nil:
            return .none
        }
    }

    private func resolveStackedAction(
        _ action: ThreadGitStackedAction,
        confirmAction: GoatGitConfirmAction
    ) -> GitOverviewMenuSelection {
        let isDefaultRef = status?.isDefaultRef ?? false
        if status?.refName != nil,
           ThreadGitActionsLogic.requiresDefaultBranchConfirmation(action: action, isDefaultBranch: isDefaultRef) {
            return .navigate(.gitConfirm(thread, confirmAction: confirmAction))
        }
        return .dismissAndRunAction(ThreadGitActionRequest(action: action))
    }

    public func presentAlert(title: String, message: String) {
        alertTitle = title
        alertMessage = message
        isAlertPresented = true
    }

    public func reportOpenPRFailed() {
        presentAlert(
            title: GitL10n.unableToOpenPRTitle(terminology.shortLabel),
            message: GitL10n.unableToOpenPRMessage(terminology.singular)
        )
    }

    @discardableResult
    public func runAction(_ input: ThreadGitActionRequest) async -> ThreadGitActionOutcome? {
        guard canWriteSourceControl, !isBusy else { return nil }
        isBusy = true
        defer { isBusy = false }
        connectionErrorMessage = nil
        guard let outcome = await feedbackStore.runTrackedAction(client: client, thread: thread, input: input) else {
            return nil
        }
        status = outcome.updatedStatus
        connectionErrorMessage = nil
        await resolveFallbackProjectIdIfNeeded()
        return outcome
    }

    var pullRequestDraft: ThreadGitPullRequestDraft {
        guard let kept = feedbackStore.pullRequestDrafts[thread], kept.branch == status?.refName else { return ThreadGitPullRequestDraft() }
        return kept.draft
    }

    func createPullRequest(_ draft: ThreadGitPullRequestDraft) async {
        feedbackStore.pullRequestDrafts[thread] = (status?.refName, draft)
        if await runAction(ThreadGitActionRequest(action: .createPR, pullRequest: draft)) != nil {
            feedbackStore.pullRequestDrafts[thread] = nil
        }
    }

    @discardableResult
    public func pullLatest() async -> ThreadGitActionOutcome? {
        guard let row = pullLatestRow, !row.disabled else { return nil }
        isBusy = true
        defer { isBusy = false }
        connectionErrorMessage = nil
        guard let outcome = await feedbackStore.runTrackedPull(client: client, thread: thread) else {
            return nil
        }
        status = outcome.updatedStatus
        connectionErrorMessage = nil
        await resolveFallbackProjectIdIfNeeded()
        return outcome
    }

    private func runPullRequestLinkMutation(errorTitle: String, _ work: () async throws -> ThreadGitStatusSnapshot) async -> Bool {
        do {
            status = try await work()
            feedbackStore.recordStatusChange(for: thread)
            return true
        } catch {
            presentAlert(title: errorTitle, message: error.localizedDescription)
            return false
        }
    }

    @discardableResult
    public func linkPullRequest(reference: String) async -> Bool {
        let trimmed = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        let singular = terminology.singular
        guard Self.isValidPullRequestReference(trimmed) else {
            presentAlert(
                title: GitL10n.couldNotLinkPRTitle(singular),
                message: GitL10n.couldNotLinkPRHint(singular)
            )
            return false
        }
        return await runPullRequestLinkMutation(errorTitle: GitL10n.couldNotLinkPRTitle(singular)) {
            try await client.linkThreadPullRequest(thread: thread, reference: trimmed)
        }
    }

    @discardableResult
    public func unlinkPullRequest(_ link: ThreadGitLinkedPullRequest) async -> Bool {
        await runPullRequestLinkMutation(errorTitle: GitL10n.couldNotUnlinkPRTitle(terminology.singular)) {
            try await client.unlinkThreadPullRequest(thread: thread, url: link.url)
        }
    }

    @discardableResult
    public func toggleWatch(_ link: ThreadGitLinkedPullRequest) async -> Bool {
        await runPullRequestLinkMutation(errorTitle: GitL10n.couldNotUpdateWatchTitle()) {
            try await client.setThreadPullRequestWatch(thread: thread, url: link.url, watching: !link.isWatching)
        }
    }

    private static func isValidPullRequestReference(_ trimmed: String) -> Bool {
        guard !trimmed.isEmpty else { return false }
        if ThreadGitPullRequestRouting.parseChangeRequestURL(trimmed) != nil {
            return true
        }
        let digits = trimmed.hasPrefix("#") ? String(trimmed.dropFirst()) : trimmed
        return !digits.isEmpty && digits.allSatisfy(\.isNumber) && (Int(digits) ?? 0) > 0
    }

    // MARK: - PAR-11 Live VCS Status Subscription & PAR-13 Refresh Upstream

    public private(set) var lastVcsStatusRevision: UInt64 = 0

    /// Subscribes to `subscribe_vcs_status` while `GitOverviewSheetView` is open; unsubscribes cleanly on disappear.
    public func observeLiveStatusChanges(
        includePR: Bool? = true,
        includeBranchChanges: Bool? = true,
        cwdOverride: String? = nil
    ) async {
        guard let liveSubs = client as? any GoatLiveSubscriptionsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else {
            return
        }
        let scopedThread = HostScopedThreadID.format(
            environmentID: thread.environmentId,
            threadID: thread.threadId
        )
        var seenInitial = false
        for await event in liveSubs.subscribeVcsStatus(
            environmentID: thread.environmentId,
            cwd: cwd,
            threadID: scopedThread,
            includePR: includePR,
            includeBranchChanges: includeBranchChanges
        ) {
            if Task.isCancelled { break }
            if !seenInitial {
                seenInitial = true
                lastVcsStatusRevision = event.revision
                if status != nil { continue }
            } else if event.revision == lastVcsStatusRevision {
                continue
            }
            lastVcsStatusRevision = event.revision
            await refresh()
        }
    }

    /// Calls `vcs_refresh_upstream` (`PAR-13`) and refreshes the overview snapshot.
    @discardableResult
    public func refreshUpstream(
        includePR: Bool? = true,
        includeBranchChanges: Bool? = true,
        cwdOverride: String? = nil
    ) async -> ThreadGitStatusSummary? {
        guard let ops = client as? any GoatGitAndWorkspaceOpsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else {
            return nil
        }
        isRefreshing = true
        defer { isRefreshing = false }
        do {
            let summary = try await ops.refreshVcsUpstream(
                environmentID: thread.environmentId,
                cwd: cwd,
                threadID: HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId),
                includePR: includePR,
                includeBranchChanges: includeBranchChanges
            )
            feedbackStore.recordStatusChange(for: thread)
            await refresh()
            return summary
        } catch {
            presentAlert(title: GitL10n.couldNotRefreshUpstreamTitle(), message: error.localizedDescription)
            return nil
        }
    }
}
