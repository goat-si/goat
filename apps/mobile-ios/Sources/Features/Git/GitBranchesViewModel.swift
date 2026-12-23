import Foundation
import Observation

/// ViewModel for `GitBranchesSheetView` (RN `GitBranchesSheet.tsx`).
@MainActor
@Observable
public final class GitBranchesViewModel {
    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore
    public let gitWriteStore: RustGitWriteStoreBridge

    public private(set) var status: ThreadGitStatusSnapshot?
    public private(set) var branches: [ThreadGitBranchEntry] = []
    public private(set) var nextCursor: String?
    public private(set) var isLoadingBranches = false
    public private(set) var isFetchingNextPage = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?
    public private(set) var allowsLoadRetry = true

    /// Filters the lists at once. searchBranches then asks the computer, which also finds branches past the loaded pages.
    public var branchQuery: String = ""
    private var searchResults: [ThreadGitBranchEntry]?
    private var searchCursor: String?
    private var searchGeneration: UInt64 = 0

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
        self.gitWriteStore = RustGitWriteStoreBridge(
            environmentID: thread.environmentId,
            repoPath: initialStatus?.worktreePath ?? "."
        )
        self.status = initialStatus
        self.branches = initialBranches
        self.nextCursor = initialNextCursor
        self.gitWriteStore.applySnapshot(status: initialStatus, branches: initialBranches)
    }

    public var currentBranchLabel: String {
        status?.refName ?? GitL10n.detachedHead()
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
            worktreeBaseBranchOverride ?? status?.refName ?? "main"
        }
        set {
            worktreeBaseBranchOverride = newValue
        }
    }

    private var trimmedBranchQuery: String { branchQuery.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var visibleBranches: [ThreadGitBranchEntry] {
        let query = trimmedBranchQuery
        guard !query.isEmpty else { return branches }
        return (searchResults ?? branches).filter { $0.name.range(of: query, options: .caseInsensitive) != nil }
    }

    public var localBranches: [ThreadGitBranchEntry] {
        visibleBranches.filter { !$0.isRemote }
    }

    /// The host leaves out origin branches that already have a local one.
    public var remoteBranches: [ThreadGitBranchEntry] {
        visibleBranches.filter(\.isRemote)
    }

    public var hasMoreBranches: Bool {
        (searchResults == nil ? nextCursor : searchCursor) != nil
    }

    public func searchBranches() async {
        searchGeneration &+= 1
        let generation = searchGeneration
        let query = trimmedBranchQuery
        guard !query.isEmpty, let remote = client as? any GoatGitRemoteClientProtocol else {
            searchResults = nil
            searchCursor = nil
            return
        }
        // A failed search leaves the loaded branches, filtered on the phone.
        let page = try? await remote.searchThreadGitBranches(thread: thread, query: query, cursor: nil)
        guard generation == searchGeneration, !Task.isCancelled else { return }
        searchResults = page?.branches
        searchCursor = page?.nextCursor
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

    /// True when `branch` should display its trailing delete button (`!isBusy` is checked separately
    /// by `canDeleteBranch` so the row does not reflow while a mutation is running).
    public func showsDeleteAction(for branch: ThreadGitBranchEntry, cwdOverride: String? = nil) -> Bool {
        guard canManageBranchRefs,
              !branch.current,
              !branch.isDefault,
              !branch.isRemote,
              !isOccupiedInAnotherWorktree(branch),
              client is any GoatGitAndWorkspaceOpsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else {
            return false
        }
        return true
    }

    /// True when `branch` can be safely deleted right now (`S1-P2-2`):
    /// non-current, non-default, non-remote, not occupied in another worktree, not busy, and backed by a live/ops client.
    public func canDeleteBranch(_ branch: ThreadGitBranchEntry, cwdOverride: String? = nil) -> Bool {
        !isBusy && showsDeleteAction(for: branch, cwdOverride: cwdOverride)
    }

    public func subtitle(for branch: ThreadGitBranchEntry, locale: Locale = GoatL10n.activeLocale) -> String {
        if let branchWorktree = branch.worktreePath {
            return branchWorktree == currentWorktreePath
                ? GitL10n.checkedOutHere(locale: locale)
                : GitL10n.checkedOutElsewhere(locale: locale)
        }
        if branch.isRemote { return ForgeText.remoteBranchHint.string(locale) }
        return branch.isDefault
            ? GitL10n.defaultBranch(locale: locale)
            : GitL10n.localBranch(locale: locale)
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
            gitWriteStore.applySnapshot(status: status, branches: branches)
            loadErrorMessage = nil
            allowsLoadRetry = true
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoadingBranches = false
    }

    public func loadMore() async {
        guard !isFetchingNextPage else { return }
        let generation = searchGeneration
        isFetchingNextPage = true
        defer { isFetchingNextPage = false }
        do {
            if let found = searchResults {
                guard let cursor = searchCursor, let remote = client as? any GoatGitRemoteClientProtocol else { return }
                let page = try await remote.searchThreadGitBranches(thread: thread, query: trimmedBranchQuery, cursor: cursor)
                guard generation == searchGeneration else { return }
                let known = Set(found.map(\.name))
                searchResults = found + page.branches.filter { !known.contains($0.name) }
                searchCursor = page.nextCursor
                return
            }
            guard let cursor = nextCursor else { return }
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

    private func runBranchMutation<T>(label: String, _ work: () async throws -> T) async -> T? {
        isBusy = true
        defer { isBusy = false }
        let token = feedbackStore.beginRunning(label: label, for: thread)
        do {
            let result = try await work()
            feedbackStore.recordStatusChange(for: thread)
            feedbackStore.dismissIfCurrent(for: thread, actionToken: token)
            return result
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

    /// Reconciles local `branches` entries in place after checkout or branch creation (`S1-P2-2`)
    /// so `current` and `worktreePath` never remain stale on the previously checked-out branch.
    private func reconcileLocalCurrentBranch(activeBranchName: String?, activeWorktreePath: String?) {
        guard let activeName = activeBranchName?.trimmingCharacters(in: .whitespacesAndNewlines),
              !activeName.isEmpty else {
            return
        }
        var foundActive = false
        branches = branches.map { entry in
            guard !entry.isRemote else { return entry }
            if entry.name == activeName {
                foundActive = true
                return ThreadGitBranchEntry(
                    name: entry.name,
                    current: true,
                    isDefault: entry.isDefault,
                    isRemote: entry.isRemote,
                    worktreePath: activeWorktreePath ?? entry.worktreePath
                )
            }
            let wasInThisWorktree = (activeWorktreePath != nil && entry.worktreePath == activeWorktreePath)
            if entry.current || wasInThisWorktree {
                return ThreadGitBranchEntry(
                    name: entry.name,
                    current: false,
                    isDefault: entry.isDefault,
                    isRemote: entry.isRemote,
                    worktreePath: wasInThisWorktree ? nil : entry.worktreePath
                )
            }
            return entry
        }
        if !foundActive {
            branches.append(ThreadGitBranchEntry(
                name: activeName,
                current: true,
                isDefault: status?.isDefaultRef ?? false,
                isRemote: false,
                worktreePath: activeWorktreePath
            ))
        }
    }

    @discardableResult
    public func createBranch() async -> Bool {
        guard canCreateBranch else { return false }
        let sanitized = ThreadGitActionsLogic.sanitizeFeatureBranchName(
            newBranchName.trimmingCharacters(in: .whitespacesAndNewlines)
        )
        guard !sanitized.isEmpty else { return false }
        gitWriteStore.applySnapshot(status: status, branches: branches)
        return await runBranchMutation(label: GitL10n.creatingBranch()) {
            _ = try gitWriteStore.validateCreateBranch(name: sanitized, baseRef: nil, checkout: true)
            status = try await client.createThreadGitBranch(thread: thread, branchName: sanitized)
            reconcileLocalCurrentBranch(
                activeBranchName: status?.refName ?? sanitized,
                activeWorktreePath: status?.worktreePath ?? currentWorktreePath
            )
            gitWriteStore.applySnapshot(status: status, branches: branches)
            newBranchName = ""
            return true
        } ?? false
    }

    @discardableResult
    public func createWorktree() async -> Bool {
        guard canSubmitWorktree else { return false }
        let baseBranch = worktreeBaseBranch.trimmingCharacters(in: .whitespacesAndNewlines)
        let newBranch = worktreeBranchName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !baseBranch.isEmpty, !newBranch.isEmpty else { return false }
        gitWriteStore.applySnapshot(status: status, branches: branches)
        let trimmedWT = status?.worktreePath?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let effectiveWT = trimmedWT.isEmpty ? "." : trimmedWT
        return await runBranchMutation(label: GitL10n.creatingWorktree()) {
            _ = try gitWriteStore.validateCreateWorktree(branch: newBranch, worktreePath: effectiveWT, baseRef: baseBranch)
            status = try await client.createThreadGitWorktree(
                thread: thread,
                input: ThreadGitCreateWorktreeInput(baseBranch: baseBranch, newBranch: newBranch)
            )
            gitWriteStore.applySnapshot(status: status, branches: branches)
            worktreeBranchName = ""
            return true
        } ?? false
    }

    @discardableResult
    public func checkoutBranch(_ branch: ThreadGitBranchEntry) async -> Bool {
        guard !isBranchDisabled(branch) else { return false }
        let previousWorktreePath = currentWorktreePath
        gitWriteStore.applySnapshot(status: status, branches: branches)
        return await runBranchMutation(label: GitL10n.switchingBranch()) {
            _ = try gitWriteStore.validateCheckoutBranch(name: branch.name)
            status = try await client.checkoutThreadGitBranch(thread: thread, branchName: branch.name)
            // origin/fix/login becomes the local branch fix/login.
            let localName = branch.isRemote ? branch.name.split(separator: "/").dropFirst().joined(separator: "/") : branch.name
            if branch.isRemote { branches.removeAll { $0.isRemote && $0.name == branch.name } }
            reconcileLocalCurrentBranch(
                activeBranchName: status?.refName ?? localName,
                activeWorktreePath: status?.worktreePath ?? previousWorktreePath
            )
            gitWriteStore.applySnapshot(status: status, branches: branches)
            return true
        } ?? false
    }

    // MARK: - PAR-11 Live VCS Branch Subscription & PAR-13 Branch Delete / PR Thread Prep

    public private(set) var liveBranchName: String?

    /// Subscribes to `subscribe_vcs_branch` while the branches sheet is open; unsubscribes on disappear.
    public func observeLiveBranchChanges(cwdOverride: String? = nil) async {
        guard let liveSubs = client as? any GoatLiveSubscriptionsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else { return }
        let scopedThread = HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId)
        var seenInitial = false
        for await event in liveSubs.subscribeVcsBranch(environmentID: thread.environmentId, cwd: cwd, threadID: scopedThread) {
            if Task.isCancelled { break }
            let previous = liveBranchName ?? status?.refName
            liveBranchName = event.refName
            if !seenInitial {
                seenInitial = true
                if event.refName == previous { continue }
            }
            await load()
        }
    }

    @discardableResult
    public func deleteBranch(
        _ branch: ThreadGitBranchEntry,
        force: Bool = false,
        cwdOverride: String? = nil
    ) async -> GitDeleteBranchOutcome? {
        guard canDeleteBranch(branch, cwdOverride: cwdOverride),
              let ops = client as? any GoatGitAndWorkspaceOpsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else { return nil }
        return await runBranchMutation(label: GitL10n.deletingBranch()) {
            let outcome = try await ops.deleteGitBranch(
                environmentID: thread.environmentId, cwd: cwd, branch: branch.name, force: force,
                threadID: HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId)
            )
            branches.removeAll { $0.name == outcome.branch }
            gitWriteStore.applySnapshot(status: status, branches: branches)
            return outcome
        }
    }

    @discardableResult
    public func preparePullRequestThread(
        reference: String,
        mode: GitPreparePullRequestMode = .worktree,
        cwdOverride: String? = nil
    ) async -> GitPreparePullRequestThreadOutcome? {
        let trimmedRef = reference.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRef.isEmpty, !isBusy,
              let ops = client as? any GoatGitAndWorkspaceOpsClientProtocol,
              let cwd = (cwdOverride ?? status?.worktreePath)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !cwd.isEmpty else { return nil }
        return await runBranchMutation(label: GitL10n.preparingPRBranch()) {
            try await ops.preparePullRequestThread(
                environmentID: thread.environmentId, cwd: cwd, reference: trimmedRef, mode: mode,
                threadID: HostScopedThreadID.format(environmentID: thread.environmentId, threadID: thread.threadId)
            )
        }
    }
}
