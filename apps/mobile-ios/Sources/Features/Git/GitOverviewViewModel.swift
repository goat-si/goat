import Foundation
import Observation

/// Navigation / side-effect resolution when tapping a dynamic Git action row in `GitOverviewSheetView`.
public enum GitOverviewMenuSelection: Equatable, Sendable {
    case none
    case navigate(GoatRoute)
    case replaceAndNavigate(GoatRoute)
    case dismissAndRunAction(ThreadGitActionRequest)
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
        status?.refName ?? "Detached HEAD"
    }

    public var statusSummary: String {
        ThreadGitActionsLogic.statusSummary(status)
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
        canManageBranchRefs
            ? "Switch branch, create branch, or move to a worktree"
            : "View branches and worktrees"
    }

    public var terminology: ChangeRequestTerminology {
        ThreadGitActionsLogic.changeRequestTerminology(for: status)
    }

    public var menuRows: [ThreadGitSheetMenuRow] {
        ThreadGitActionsLogic.buildSheetMenuRows(status: status, isBusy: isBusy)
    }

    public var openPullRequestRoute: GoatRoute? {
        ThreadGitPullRequestRouting.route(
            thread: thread,
            status: status,
            projectIdOverride: resolvedProjectId(preferring: nil)
        )
    }

    /// Hides the `View PR` row until the in-app `.pullRequest` route is registered and resolvable.
    public func visibleMenuRows(canOpenPullRequest: Bool) -> [ThreadGitSheetMenuRow] {
        menuRows.filter { row in
            if row.item.kind == .openPR {
                return canOpenPullRequest && openPullRequestRoute != nil
            }
            return true
        }
    }

    public var pullLatestRow: ThreadGitPullLatestRow? {
        guard behindCount > 0 else { return nil }
        return ThreadGitActionsLogic.pullLatestRow(
            behindCount: behindCount,
            canWriteSourceControl: canWriteSourceControl,
            busy: isBusy,
            isRepo: isRepo,
            gitPullSupported: status?.capabilities.gitPullSupported ?? false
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
        guard let links = status?.linkedPullRequests, !links.isEmpty else { return [] }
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
            : feedbackStore.beginRunning(label: "Refreshing source control status", for: thread)
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
            connectionErrorMessage = nil
            allowsLoadRetry = true
            await resolveFallbackProjectIdIfNeeded()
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

    public func dismissConnectionError() {
        connectionErrorMessage = nil
    }

    /// Resolves a menu row tap into its RN-aligned navigation, alert, or background action effect.
    /// Never falls back to Safari for `View PR` (P7T2a-02): navigates to `.pullRequest` when registered.
    public func resolveSelection(
        for row: ThreadGitSheetMenuRow,
        canOpenPullRequest: Bool = false
    ) -> GitOverviewMenuSelection {
        guard !row.item.disabled else { return .none }

        if row.item.kind == .openPR {
            guard canOpenPullRequest else { return .none }
            guard let route = openPullRequestRoute else {
                return .showAlert(
                    title: "No open \(terminology.shortLabel)",
                    message: "This branch does not have an open \(terminology.singular)."
                )
            }
            return .replaceAndNavigate(route)
        }

        guard canWriteSourceControl else { return .none }

        switch row.item.dialogAction {
        case .commit:
            return .navigate(.gitCommit(thread))
        case .push:
            return resolveStackedAction(.push, confirmAction: .push)
        case .createPR:
            return resolveStackedAction(.createPR, confirmAction: .createPR)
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
            title: "Unable to open \(terminology.shortLabel)",
            message: "The \(terminology.singular) could not be opened."
        )
    }

    @discardableResult
    public func runAction(_ input: ThreadGitActionRequest) async -> ThreadGitActionOutcome? {
        guard canWriteSourceControl, !isBusy else { return nil }
        isBusy = true
        defer { isBusy = false }
        connectionErrorMessage = nil
        let token = feedbackStore.beginRunning(
            label: ThreadGitActionFeedbackStore.runningLabel(for: input.action),
            for: thread
        )
        do {
            let outcome = try await client.runThreadGitAction(
                thread: thread,
                input: input,
                onProgress: { [feedbackStore, thread] event in
                    feedbackStore.applyProgressEvent(event, for: thread, actionToken: token)
                }
            )
            status = outcome.updatedStatus
            connectionErrorMessage = nil
            await resolveFallbackProjectIdIfNeeded()
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            feedbackStore.recordSuccess(
                title: title.isEmpty ? "Source control updated" : title,
                description: outcome.description,
                prUrl: outcome.prURL,
                for: thread,
                actionToken: token
            )
            return outcome
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return nil
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return nil
        }
    }

    @discardableResult
    public func pullLatest() async -> ThreadGitActionOutcome? {
        guard let row = pullLatestRow, !row.disabled else { return nil }
        isBusy = true
        defer { isBusy = false }
        connectionErrorMessage = nil
        let token = feedbackStore.beginRunning(label: "Pulling latest changes", for: thread)
        do {
            let outcome = try await client.pullThreadGitBranch(thread: thread)
            status = outcome.updatedStatus
            connectionErrorMessage = nil
            await resolveFallbackProjectIdIfNeeded()
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            feedbackStore.recordSuccess(
                title: title.isEmpty ? "Pulled latest" : title,
                description: outcome.description,
                prUrl: outcome.prURL,
                for: thread,
                actionToken: token
            )
            return outcome
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return nil
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return nil
        }
    }

    @discardableResult
    public func linkPullRequest(reference: String) async -> Bool {
        let trimmed = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        let singular = terminology.singular
        guard Self.isValidPullRequestReference(trimmed) else {
            presentAlert(
                title: "Couldn't link this \(singular)",
                message: "Use a \(singular) URL, 123, or #123."
            )
            return false
        }
        do {
            status = try await client.linkThreadPullRequest(thread: thread, reference: trimmed)
            // The header reloads its Git chrome on this revision (P14B-05).
            feedbackStore.recordStatusChange(for: thread)
            return true
        } catch {
            presentAlert(
                title: "Couldn't link this \(singular)",
                message: error.localizedDescription
            )
            return false
        }
    }

    @discardableResult
    public func unlinkPullRequest(_ link: ThreadGitLinkedPullRequest) async -> Bool {
        do {
            status = try await client.unlinkThreadPullRequest(thread: thread, url: link.url)
            feedbackStore.recordStatusChange(for: thread)
            return true
        } catch {
            presentAlert(
                title: "Couldn't unlink this \(terminology.singular)",
                message: error.localizedDescription
            )
            return false
        }
    }

    @discardableResult
    public func toggleWatch(_ link: ThreadGitLinkedPullRequest) async -> Bool {
        do {
            status = try await client.setThreadPullRequestWatch(
                thread: thread,
                url: link.url,
                watching: !link.isWatching
            )
            feedbackStore.recordStatusChange(for: thread)
            return true
        } catch {
            presentAlert(
                title: "Couldn't update watch",
                message: error.localizedDescription
            )
            return false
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
}
