import Foundation
import Observation

/// ViewModel for `GitBranchesSheetView` (RN `GitBranchesSheet.tsx`).
@MainActor
@Observable
public final class GitBranchesViewModel {
    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore

    public private(set) var status: ThreadGitStatusSnapshot?
    public private(set) var branches: [ThreadGitBranchEntry] = []
    public private(set) var nextCursor: String?
    public private(set) var isLoadingBranches = false
    public private(set) var isFetchingNextPage = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?
    public private(set) var allowsLoadRetry = true

    public var newBranchName: String = ""
    private var worktreeBaseBranchOverride: String?
    public var worktreeBranchName: String = ""

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        feedbackStore: ThreadGitActionFeedbackStore = .shared,
        initialStatus: ThreadGitStatusSnapshot? = nil,
        initialBranches: [ThreadGitBranchEntry] = [],
        initialNextCursor: String? = nil
    ) {
        self.thread = thread
        self.client = client
        self.feedbackStore = feedbackStore
        self.status = initialStatus
        self.branches = initialBranches
        self.nextCursor = initialNextCursor
    }

    public var currentBranchLabel: String {
        status?.refName ?? "Detached HEAD"
    }

    public var currentWorktreePath: String? {
        status?.worktreePath
    }

    public var canManageBranchRefs: Bool {
        status?.capabilities.canManageBranchRefs ?? false
    }

    public var canCreateWorktree: Bool {
        status?.capabilities.canCreateWorktree ?? canManageBranchRefs
    }

    public var worktreeBaseBranch: String {
        get {
            worktreeBaseBranchOverride
                ?? (currentBranchLabel == "Detached HEAD" ? "main" : currentBranchLabel)
        }
        set {
            worktreeBaseBranchOverride = newValue
        }
    }

    public var localBranches: [ThreadGitBranchEntry] {
        branches.filter { !$0.isRemote }
    }

    public var canCreateBranch: Bool {
        canManageBranchRefs
            && !isBusy
            && !newBranchName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var canSubmitWorktree: Bool {
        canCreateWorktree
            && !isBusy
            && !worktreeBaseBranch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !worktreeBranchName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func isOccupiedInAnotherWorktree(_ branch: ThreadGitBranchEntry) -> Bool {
        guard let branchWorktree = branch.worktreePath else { return false }
        return branchWorktree != currentWorktreePath
    }

    public func isBranchDisabled(_ branch: ThreadGitBranchEntry) -> Bool {
        !canManageBranchRefs || isBusy || isOccupiedInAnotherWorktree(branch)
    }

    public func subtitle(for branch: ThreadGitBranchEntry) -> String {
        if let branchWorktree = branch.worktreePath {
            return branchWorktree == currentWorktreePath
                ? "Checked out in this thread"
                : "Checked out in another worktree"
        }
        return branch.isDefault ? "Default branch" : "Local branch"
    }

    public func load() async {
        isLoadingBranches = branches.isEmpty
        loadErrorMessage = nil
        allowsLoadRetry = true
        do {
            status = try await client.loadThreadGitStatus(thread: thread)
            let page = try await client.loadThreadGitBranches(thread: thread, cursor: nil)
            branches = page.branches
            nextCursor = page.nextCursor
            loadErrorMessage = nil
            allowsLoadRetry = true
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoadingBranches = false
    }

    public func loadMore() async {
        guard let cursor = nextCursor, !isFetchingNextPage else { return }
        isFetchingNextPage = true
        defer { isFetchingNextPage = false }
        do {
            let page = try await client.loadThreadGitBranches(thread: thread, cursor: cursor)
            var existingNames = Set(branches.map(\.name))
            for entry in page.branches where existingNames.insert(entry.name).inserted {
                branches.append(entry)
            }
            nextCursor = page.nextCursor
        } catch is CancellationError {
            return
        } catch {
            if !feedbackStore.isRunning(for: thread) {
                feedbackStore.recordFailure(
                    title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                    description: error.localizedDescription,
                    for: thread
                )
            }
        }
    }

    @discardableResult
    public func createBranch() async -> Bool {
        guard canCreateBranch else { return false }
        let sanitized = ThreadGitActionsLogic.sanitizeFeatureBranchName(
            newBranchName.trimmingCharacters(in: .whitespacesAndNewlines)
        )
        guard !sanitized.isEmpty else { return false }

        isBusy = true
        defer { isBusy = false }
        let token = feedbackStore.beginRunning(label: "Creating branch", for: thread)
        do {
            status = try await client.createThreadGitBranch(thread: thread, branchName: sanitized)
            newBranchName = ""
            feedbackStore.recordStatusChange(for: thread)
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return true
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return false
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return false
        }
    }

    @discardableResult
    public func createWorktree() async -> Bool {
        guard canSubmitWorktree else { return false }
        let baseBranch = worktreeBaseBranch.trimmingCharacters(in: .whitespacesAndNewlines)
        let newBranch = worktreeBranchName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !baseBranch.isEmpty, !newBranch.isEmpty else { return false }

        isBusy = true
        defer { isBusy = false }
        let token = feedbackStore.beginRunning(label: "Creating worktree", for: thread)
        do {
            status = try await client.createThreadGitWorktree(
                thread: thread,
                input: ThreadGitCreateWorktreeInput(baseBranch: baseBranch, newBranch: newBranch)
            )
            worktreeBranchName = ""
            feedbackStore.recordStatusChange(for: thread)
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return true
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return false
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return false
        }
    }

    @discardableResult
    public func checkoutBranch(_ branch: ThreadGitBranchEntry) async -> Bool {
        guard !isBranchDisabled(branch) else { return false }
        isBusy = true
        defer { isBusy = false }
        let token = feedbackStore.beginRunning(label: "Switching branch", for: thread)
        do {
            status = try await client.checkoutThreadGitBranch(thread: thread, branchName: branch.name)
            feedbackStore.recordStatusChange(for: thread)
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return true
        } catch is CancellationError {
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return false
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread,
                actionToken: token
            )
            return false
        }
    }
}
