import Foundation
import Observation

/// ViewModel for `GitConfirmSheetView` (RN `GitConfirmSheet.tsx`).
@MainActor
@Observable
public final class GitConfirmViewModel {
    public let thread: GoatThreadRef
    public let confirmAction: GoatGitConfirmAction?
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore

    public private(set) var status: ThreadGitStatusSnapshot?
    public private(set) var isLoading = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?
    public private(set) var allowsLoadRetry = true

    public init(
        thread: GoatThreadRef,
        confirmAction: GoatGitConfirmAction?,
        client: any GoatCoreClientProtocol,
        feedbackStore: ThreadGitActionFeedbackStore = .shared,
        initialStatus: ThreadGitStatusSnapshot? = nil
    ) {
        self.thread = thread
        self.confirmAction = confirmAction
        self.client = client
        self.feedbackStore = feedbackStore
        self.status = initialStatus
    }

    public var includesCommit: Bool {
        confirmAction == .commitPush || confirmAction == .commitPushPR
    }

    public var canWriteSourceControl: Bool {
        status?.capabilities.canWriteSourceControl ?? false
    }

    public var canChangeThreadBranch: Bool {
        status?.capabilities.canChangeThreadBranch ?? false
    }

    public var canManageBranchRefs: Bool {
        status?.capabilities.canManageBranchRefs ?? false
    }

    public var canFeatureBranchContinue: Bool {
        canWriteSourceControl && (includesCommit ? canChangeThreadBranch : canManageBranchRefs)
    }

    public var terminology: ChangeRequestTerminology {
        ThreadGitActionsLogic.changeRequestTerminology(for: status)
    }

    public var copy: ThreadGitDefaultBranchConfirmCopy? {
        guard let confirmAction,
              let branchName = status?.refName,
              !branchName.isEmpty else {
            return nil
        }
        return ThreadGitActionsLogic.resolveDefaultBranchActionDialogCopy(
            action: confirmAction,
            branchName: branchName,
            terminology: terminology
        )
    }

    public var canContinueOnDefaultBranch: Bool {
        canWriteSourceControl && copy != nil && !isBusy
    }

    public var canContinueOnFeatureBranch: Bool {
        canFeatureBranchContinue && copy != nil && !isBusy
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
            allowsLoadRetry = true
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoading = false
    }

    /// Runs the confirmed action directly on the current default branch.
    @discardableResult
    public func continueOnDefaultBranch() async -> ThreadGitActionOutcome? {
        guard canContinueOnDefaultBranch, let confirmAction else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await feedbackStore.runTrackedAction(
            client: client,
            thread: thread,
            input: ThreadGitActionRequest(action: ThreadGitStackedAction(confirmAction))
        )
        if let outcome { status = outcome.updatedStatus }
        return outcome
    }

    /// Creates or switches to a feature branch and runs the confirmed action there.
    @discardableResult
    public func continueOnFeatureBranch() async -> ThreadGitActionOutcome? {
        guard canContinueOnFeatureBranch, let confirmAction else { return nil }
        isBusy = true
        defer { isBusy = false }
        let stackedAction = ThreadGitStackedAction(confirmAction)

        if includesCommit {
            let outcome = await feedbackStore.runTrackedAction(
                client: client,
                thread: thread,
                input: ThreadGitActionRequest(action: stackedAction, featureBranch: true)
            )
            if let outcome { status = outcome.updatedStatus }
            return outcome
        }

        let token = feedbackStore.beginRunning(
            label: ThreadGitActionFeedbackStore.runningLabel(for: stackedAction),
            for: thread
        )
        do {
            let localNames = try await loadAllLocalBranchNames()
            let newBranchName = ThreadGitActionsLogic.resolveAutoFeatureBranchName(
                existingBranchNames: localNames
            )
            let writeStore = RustGitWriteStoreBridge(
                environmentID: thread.environmentId,
                repoPath: status?.worktreePath ?? "."
            )
            let branchEntries = localNames.map { ThreadGitBranchEntry(name: $0, current: $0 == status?.refName, isDefault: false, isRemote: false) }
            writeStore.applySnapshot(status: status, branches: branchEntries)
            _ = try writeStore.validateCreateBranch(name: newBranchName, baseRef: nil, checkout: true)
            status = try await client.createThreadGitBranch(thread: thread, branchName: newBranchName)
            let outcome = try await client.runThreadGitAction(
                thread: thread,
                input: ThreadGitActionRequest(action: stackedAction),
                onProgress: { [feedbackStore, thread] event in
                    feedbackStore.applyProgressEvent(event, for: thread, actionToken: token)
                }
            )
            status = outcome.updatedStatus
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            feedbackStore.recordSuccess(
                title: title.isEmpty ? GitL10n.sourceControlUpdated() : title,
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

    private func loadAllLocalBranchNames() async throws -> [String] {
        var localNames: [String] = []
        var visitedCursors: Set<String> = []
        var cursor: String?
        for _ in 0..<50 {
            let page = try await client.loadThreadGitBranches(thread: thread, cursor: cursor)
            localNames.append(contentsOf: page.branches.filter { !$0.isRemote }.map(\.name))
            guard let nextCursor = page.nextCursor,
                  !nextCursor.isEmpty,
                  visitedCursors.insert(nextCursor).inserted
            else {
                break
            }
            cursor = nextCursor
        }
        return localNames
    }
}
