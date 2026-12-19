import Foundation
import Observation

/// Navigation / side-effect resolution when tapping a dynamic Git action row in `GitOverviewSheetView`.
public enum GitOverviewMenuSelection: Equatable, Sendable {
    case none
    case navigate(GoatRoute)
    case dismissAndRunAction(ThreadGitActionRequest)
    case openURL(URL)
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
    public private(set) var isLoading = false
    public private(set) var isRefreshing = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?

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

    public func load() async {
        if status == nil {
            isLoading = true
        }
        loadErrorMessage = nil
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
        } catch {
            loadErrorMessage = error.localizedDescription
        }
        isLoading = false
    }

    public func refresh() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
        } catch {
            if status == nil {
                loadErrorMessage = error.localizedDescription
            } else {
                feedbackStore.recordFailure(
                    title: "Could not refresh git status",
                    description: error.localizedDescription,
                    for: thread
                )
            }
        }
    }

    /// Resolves a menu row tap into its RN-aligned navigation, URL, alert, or background action effect.
    public func resolveSelection(for row: ThreadGitSheetMenuRow) -> GitOverviewMenuSelection {
        guard !row.item.disabled else { return .none }

        if row.item.kind == .openPR {
            let pr = status?.pr
            guard pr?.state == "open",
                  let rawURL = pr?.url?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawURL.isEmpty else {
                return .showAlert(
                    title: "No open \(terminology.shortLabel)",
                    message: "This branch does not have an open \(terminology.singular)."
                )
            }
            guard let url = URL(string: rawURL),
                  let scheme = url.scheme?.lowercased(),
                  scheme == "http" || scheme == "https" else {
                return .showAlert(
                    title: "Unable to open \(terminology.shortLabel)",
                    message: "The \(terminology.singular) could not be opened."
                )
            }
            return .openURL(url)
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
        feedbackStore.dismiss(for: thread)
        do {
            let outcome = try await client.runThreadGitAction(thread: thread, input: input)
            status = outcome.updatedStatus
            return outcome
        } catch {
            feedbackStore.recordFailure(
                title: failureTitle(for: input.action),
                description: error.localizedDescription,
                for: thread
            )
            return nil
        }
    }

    @discardableResult
    public func pullLatest() async -> ThreadGitActionOutcome? {
        guard let row = pullLatestRow, !row.disabled else { return nil }
        isBusy = true
        defer { isBusy = false }
        feedbackStore.dismiss(for: thread)
        do {
            let outcome = try await client.pullThreadGitBranch(thread: thread)
            status = outcome.updatedStatus
            return outcome
        } catch {
            feedbackStore.recordFailure(
                title: "Pull failed",
                description: error.localizedDescription,
                for: thread
            )
            return nil
        }
    }

    private func failureTitle(for action: ThreadGitStackedAction) -> String {
        switch action {
        case .commit:
            return "Commit failed"
        case .push:
            return "Push failed"
        case .createPR:
            return "Create \(terminology.shortLabel) failed"
        case .commitPush:
            return "Commit & push failed"
        case .commitPushPR:
            return "Commit, push & \(terminology.shortLabel) failed"
        }
    }
}
