import Foundation
import Observation

/// Presentation ViewModel for the GOAT 2 Native M4-B Git Write domain.
///
/// Manages staging/unstaging selections, commit drafting with live inline validation,
/// branch & worktree mutations, and single-use destructive confirmation challenges.
@Observable
@MainActor
public final class GitWriteViewModel {
    private let client: any GitWriteClientProtocol
    private let nowProvider: @Sendable () -> UInt64

    public private(set) var loadState: GitWriteLoadState = .idle
    public private(set) var selectedStagePaths: Set<String> = []
    public private(set) var selectedUnstagePaths: Set<String> = []
    public var commitDraft: GitCommitDraft = GitCommitDraft()
    public var pickerState: BranchWorktreePickerState = BranchWorktreePickerState()
    public var stashMessage: String = ""
    public var stashIncludeUntracked: Bool = false
    public private(set) var activeConfirmation: ActiveConfirmationDialogState?
    public private(set) var isBusy: Bool = false
    public private(set) var feedback: GitWriteFeedback?
    public private(set) var lastError: GitWriteDomainError?

    /// Persisted across `.loading` transitions so repo/worktree switches during `load()` are never missed.
    private var lastLoadedRepoPath: String?
    private var lastLoadedEnvironmentId: String?
    private var inFlightConfirmationTokens: Set<String> = []
    private var consumedConfirmationTokens: Set<String> = []
    private var loadGeneration: UInt64 = 0
    private var stableLoadStateBeforeLoading: GitWriteLoadState = .idle

    public init(
        client: any GitWriteClientProtocol,
        nowProvider: @escaping @Sendable () -> UInt64 = { UInt64(max(0, Date().timeIntervalSince1970 * 1000)) }
    ) {
        self.client = client
        self.nowProvider = nowProvider
    }

    // MARK: - Derived State

    public var snapshot: GitRepoSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var stagedFiles: [GitWorkingFile] {
        snapshot?.stagedFiles ?? []
    }

    public var unstagedFiles: [GitWorkingFile] {
        snapshot?.unstagedFiles ?? []
    }

    public var hasMergeConflicts: Bool {
        snapshot?.effectiveHasMergeConflicts ?? false
    }

    public var commitSubjectCharCount: Int {
        commitDraft.subject.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.count
    }

    public var commitValidationError: GitWriteDomainError? {
        guard let snapshot else { return nil }
        do {
            try GitWriteValidation.validateCommitDraft(commitDraft, snapshot: snapshot)
            return nil
        } catch let error as GitWriteDomainError {
            return error
        } catch {
            return .domain(error.localizedDescription)
        }
    }

    public var commitValidationMessage: String? {
        commitValidationError?.localizedDescription
    }

    public var canCommit: Bool {
        !isBusy && snapshot != nil && commitValidationError == nil
    }

    public var isConfirmationArmed: Bool {
        get { activeConfirmation?.isArmed ?? false }
        set { setConfirmationArmed(newValue) }
    }

    public func setConfirmationArmed(_ armed: Bool) {
        guard var current = activeConfirmation else { return }
        current.isArmed = armed
        activeConfirmation = current
    }

    public func remainingConfirmationSeconds() -> Int {
        guard let challenge = activeConfirmation?.challenge else { return 0 }
        return challenge.remainingSeconds(at: nowProvider())
    }

    public func dismissFeedback() {
        feedback = nil
    }

    // MARK: - Snapshot Loading

    public func load() async {
        guard !Task.isCancelled else { return }
        loadGeneration &+= 1
        let expectedGen = loadGeneration
        if case .loading = loadState {
            // Preserve prior non-loading state across overlapping refreshes.
        } else {
            stableLoadStateBeforeLoading = loadState
        }
        loadState = .loading
        lastError = nil
        feedback = nil
        do {
            let loaded = try await client.loadSnapshot()
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            applyLoadedSnapshot(loaded)
        } catch is CancellationError {
            if case .loading = loadState {
                loadState = stableLoadStateBeforeLoading
            }
            return
        } catch let error as GitWriteDomainError {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            lastError = error
            if case .offline(let message) = error {
                loadState = .offline(message)
            } else {
                loadState = .failed(error.localizedDescription)
            }
            stableLoadStateBeforeLoading = loadState
        } catch {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            let wrapped = GitWriteDomainError.domain(error.localizedDescription)
            lastError = wrapped
            loadState = .failed(error.localizedDescription)
            stableLoadStateBeforeLoading = loadState
        }
    }

    // MARK: - Stage & Unstage

    public func toggleStageSelection(_ path: String) {
        if selectedStagePaths.remove(path) != nil {
            return
        }
        guard unstagedFiles.contains(where: { $0.path == path }) else { return }
        selectedStagePaths.insert(path)
    }

    public func toggleUnstageSelection(_ path: String) {
        if selectedUnstagePaths.remove(path) != nil {
            return
        }
        guard stagedFiles.contains(where: { $0.path == path }) else { return }
        selectedUnstagePaths.insert(path)
    }

    public func stageSelected() async {
        let paths = selectedStagePaths.sorted()
        await performMutation(successMessage: "Staged \(paths.count) file(s).") { [client] in
            try await client.stage(paths: paths)
        } onSuccess: {
            selectedStagePaths.removeAll()
        }
    }

    public func unstageSelected() async {
        let paths = selectedUnstagePaths.sorted()
        await performMutation(successMessage: "Unstaged \(paths.count) file(s).") { [client] in
            try await client.unstage(paths: paths)
        } onSuccess: {
            selectedUnstagePaths.removeAll()
        }
    }

    public func stageSingleFile(_ path: String) async {
        await performMutation(successMessage: "Staged \(path).") { [client] in
            try await client.stage(paths: [path])
        } onSuccess: {
            selectedStagePaths.remove(path)
        }
    }

    public func unstageSingleFile(_ path: String) async {
        await performMutation(successMessage: "Unstaged \(path).") { [client] in
            try await client.unstage(paths: [path])
        } onSuccess: {
            selectedUnstagePaths.remove(path)
        }
    }

    // MARK: - Commit

    public func commit() async {
        let draft = commitDraft
        await performMutation(successMessage: draft.amend ? "Amended commit." : "Created commit.") { [client] in
            try await client.commit(draft: draft)
        } onSuccess: {
            commitDraft = GitCommitDraft()
        }
    }

    // MARK: - Branches & Worktrees

    public func checkoutBranch(_ name: String) async {
        await performMutation(successMessage: "Switched to branch '\(name)'.") { [client] in
            try await client.checkoutBranch(name: name)
        } onSuccess: {
            pickerState.isPresented = false
        }
    }

    public func createBranch(name: String, baseRef: String? = nil, checkout: Bool) async {
        let trimmedBase = baseRef?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedBase = (trimmedBase?.isEmpty == false) ? trimmedBase : nil
        let msg = checkout ? "Created and checked out '\(name)'." : "Created branch '\(name)'."
        await performMutation(successMessage: msg) { [client] in
            try await client.createBranch(name: name, baseRef: resolvedBase, checkout: checkout)
        } onSuccess: {
            pickerState.newBranchName = ""
            pickerState.newBranchBaseRef = ""
            if checkout {
                pickerState.isPresented = false
            }
        }
    }

    public func switchWorktree(path: String) async {
        await performMutation(successMessage: "Switched worktree to \(path).") { [client] in
            try await client.switchWorktree(path: path)
        } onSuccess: {
            activeConfirmation = nil
            selectedStagePaths.removeAll()
            selectedUnstagePaths.removeAll()
            commitDraft = GitCommitDraft()
            pickerState.isPresented = false
        }
    }

    public func createWorktree(branch: String, path: String, baseRef: String? = nil) async {
        let trimmedBase = baseRef?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedBase = (trimmedBase?.isEmpty == false) ? trimmedBase : nil
        await performMutation(successMessage: "Created worktree at \(path).") { [client] in
            try await client.createWorktree(branch: branch, worktreePath: path, baseRef: resolvedBase)
        } onSuccess: {
            pickerState.newWorktreeBranch = ""
            pickerState.newWorktreePath = ""
            pickerState.newWorktreeBaseRef = ""
        }
    }

    // MARK: - Single-Use Destructive Confirmation Fence

    public func requestDiscardConfirmation(paths: [String]) async {
        guard !isBusy else { return }
        isBusy = true
        lastError = nil
        feedback = nil
        defer { isBusy = false }

        let canonicalPaths = Array(Set(paths)).sorted()
        let currentSnap = snapshot
        do {
            let challenge = try await client.requestConfirmation(
                action: .discardChanges,
                targets: canonicalPaths,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return }
            activeConfirmation = ActiveConfirmationDialogState(
                challenge: challenge,
                intent: .discard(paths: canonicalPaths),
                isArmed: false,
                branchName: currentSnap?.currentBranch ?? "",
                repoPath: currentSnap?.repoPath ?? "",
                environmentId: currentSnap?.environmentId ?? "",
                affectedPaths: canonicalPaths
            )
        } catch is CancellationError {
            return
        } catch {
            recordError(error)
        }
    }

    public func requestStashConfirmation(message: String? = nil, includeUntracked: Bool) async {
        guard !isBusy else { return }
        isBusy = true
        lastError = nil
        feedback = nil
        defer { isBusy = false }

        let targets = includeUntracked ? ["include_untracked"] : []
        let trimmedMessage = message?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedMessage = (trimmedMessage?.isEmpty == false) ? trimmedMessage : nil
        let currentSnap = snapshot
        let affectedStashPaths: [String] = (currentSnap?.files ?? [])
            .filter { includeUntracked || $0.staged || $0.unstaged || !$0.untracked }
            .map(\.path)
            .sorted()
        do {
            let challenge = try await client.requestConfirmation(
                action: .stash,
                targets: targets,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return }
            activeConfirmation = ActiveConfirmationDialogState(
                challenge: challenge,
                intent: .stash(message: resolvedMessage, includeUntracked: includeUntracked),
                isArmed: false,
                branchName: currentSnap?.currentBranch ?? "",
                repoPath: currentSnap?.repoPath ?? "",
                environmentId: currentSnap?.environmentId ?? "",
                affectedPaths: affectedStashPaths
            )
        } catch is CancellationError {
            return
        } catch {
            recordError(error)
        }
    }

    public func confirmPendingChallenge(requireArmed: Bool = false) async {
        guard let pending = activeConfirmation else {
            recordError(GitWriteDomainError.invalidConfirmationToken)
            return
        }
        let token = pending.challenge.token
        if consumedConfirmationTokens.contains(token) {
            activeConfirmation = nil
            recordError(GitWriteDomainError.invalidConfirmationToken)
            return
        }
        guard !isBusy, !inFlightConfirmationTokens.contains(token) else { return }
        if requireArmed && !pending.isArmed {
            recordError(
                GitWriteDomainError.confirmationRequired(
                    action: pending.challenge.action,
                    target: pending.challenge.targetSummary
                )
            )
            return
        }

        // Fail closed: never confirm a destructive challenge without a live verified snapshot.
        guard let currentSnap = snapshot else {
            consumedConfirmationTokens.insert(token)
            activeConfirmation = nil
            recordError(GitWriteDomainError.invalidConfirmationToken)
            return
        }

        // Guard against stale challenge issued for a different repo, environment, branch, or changed affected file set.
        let repoMismatch = !pending.repoPath.isEmpty && currentSnap.repoPath != pending.repoPath
        let envMismatch = !pending.environmentId.isEmpty && currentSnap.environmentId != pending.environmentId
        let branchMismatch = !pending.branchName.isEmpty && currentSnap.currentBranch != pending.branchName
        if repoMismatch || envMismatch || branchMismatch {
            consumedConfirmationTokens.insert(token)
            activeConfirmation = nil
            recordError(GitWriteDomainError.invalidConfirmationToken)
            return
        }
        switch pending.intent {
        case .discard(let paths):
            let currentPaths = Set(currentSnap.files.map(\.path))
            if !paths.allSatisfy({ currentPaths.contains($0) }) {
                consumedConfirmationTokens.insert(token)
                activeConfirmation = nil
                recordError(GitWriteDomainError.invalidConfirmationToken)
                return
            }
        case .stash(_, let includeUntracked):
            let liveAffectedStashPaths = currentSnap.files
                .filter { includeUntracked || $0.staged || $0.unstaged || !$0.untracked }
                .map(\.path)
                .sorted()
            if liveAffectedStashPaths != pending.affectedPaths {
                consumedConfirmationTokens.insert(token)
                activeConfirmation = nil
                recordError(GitWriteDomainError.invalidConfirmationToken)
                return
            }
        }

        isBusy = true
        inFlightConfirmationTokens.insert(token)
        lastError = nil
        feedback = nil
        defer {
            inFlightConfirmationTokens.remove(token)
            isBusy = false
        }

        do {
            // Re-fetch authoritative snapshot before executing a destructive mutation so external branch/file changes fail closed.
            let liveSnap = try await client.loadSnapshot()
            guard !Task.isCancelled else { return }

            // Re-verify active confirmation, armed state, and fresh timestamp AFTER awaiting live snapshot.
            guard let livePending = activeConfirmation, livePending.challenge.token == token else {
                consumedConfirmationTokens.insert(token)
                recordError(GitWriteDomainError.invalidConfirmationToken)
                return
            }
            if requireArmed && !livePending.isArmed {
                recordError(
                    GitWriteDomainError.confirmationRequired(
                        action: livePending.challenge.action,
                        target: livePending.challenge.targetSummary
                    )
                )
                return
            }
            let freshNowMs = nowProvider()

            let liveRepoMismatch = !pending.repoPath.isEmpty && liveSnap.repoPath != pending.repoPath
            let liveEnvMismatch = !pending.environmentId.isEmpty && liveSnap.environmentId != pending.environmentId
            let liveBranchMismatch = !pending.branchName.isEmpty && liveSnap.currentBranch != pending.branchName
            if liveRepoMismatch || liveEnvMismatch || liveBranchMismatch {
                consumedConfirmationTokens.insert(token)
                activeConfirmation = nil
                applyLoadedSnapshot(liveSnap)
                recordError(GitWriteDomainError.invalidConfirmationToken)
                return
            }
            switch pending.intent {
            case .discard(let paths):
                let livePaths = Set(liveSnap.files.map(\.path))
                if !paths.allSatisfy({ livePaths.contains($0) }) {
                    consumedConfirmationTokens.insert(token)
                    activeConfirmation = nil
                    applyLoadedSnapshot(liveSnap)
                    recordError(GitWriteDomainError.invalidConfirmationToken)
                    return
                }
            case .stash(_, let includeUntracked):
                let liveStashPaths = liveSnap.files
                    .filter { includeUntracked || $0.staged || $0.unstaged || !$0.untracked }
                    .map(\.path)
                    .sorted()
                if liveStashPaths != pending.affectedPaths {
                    consumedConfirmationTokens.insert(token)
                    activeConfirmation = nil
                    applyLoadedSnapshot(liveSnap)
                    recordError(GitWriteDomainError.invalidConfirmationToken)
                    return
                }
            }

            let updated: GitRepoSnapshot
            let message: String
            switch pending.intent {
            case .discard(let paths):
                updated = try await client.discardChanges(
                    paths: paths,
                    confirmationToken: token,
                    nowMs: freshNowMs
                )
                message = "Discarded \(paths.count) file(s)."
            case .stash(let stashMsg, let includeUntracked):
                updated = try await client.stash(
                    message: stashMsg,
                    includeUntracked: includeUntracked,
                    confirmationToken: token,
                    nowMs: freshNowMs
                )
                stashMessage = ""
                message = includeUntracked ? "Stashed working tree and untracked files." : "Stashed working tree."
            }
            consumedConfirmationTokens.insert(token)
            if activeConfirmation?.challenge.token == token {
                activeConfirmation = nil
            }
            applyLoadedSnapshot(updated)
            feedback = .success(message)
        } catch is CancellationError {
            return
        } catch let error as GitWriteDomainError {
            if error == .confirmationExpired || error == .invalidConfirmationToken {
                consumedConfirmationTokens.insert(token)
                if activeConfirmation?.challenge.token == token {
                    activeConfirmation = nil
                }
            }
            recordError(error)
        } catch {
            recordError(error)
        }
    }

    public func cancelPendingChallenge() {
        if let token = activeConfirmation?.challenge.token {
            consumedConfirmationTokens.insert(token)
        }
        activeConfirmation = nil
    }

    // MARK: - Private Helpers

    private func performMutation(
        successMessage: String,
        operation: @Sendable () async throws -> GitRepoSnapshot,
        onSuccess: () -> Void
    ) async {
        guard !isBusy else { return }
        isBusy = true
        lastError = nil
        feedback = nil
        defer { isBusy = false }

        do {
            let updated = try await operation()
            guard !Task.isCancelled else { return }
            applyLoadedSnapshot(updated)
            onSuccess()
            feedback = .success(successMessage)
        } catch is CancellationError {
            return
        } catch {
            recordError(error)
        }
    }

    private func applyLoadedSnapshot(_ snapshot: GitRepoSnapshot) {
        let previousRepoPath = lastLoadedRepoPath ?? self.snapshot?.repoPath
        let previousEnvId = lastLoadedEnvironmentId ?? self.snapshot?.environmentId
        let switchedRepo = (previousRepoPath != nil && previousRepoPath != snapshot.repoPath)
            || (previousEnvId != nil && previousEnvId != snapshot.environmentId)
        lastLoadedRepoPath = snapshot.repoPath
        lastLoadedEnvironmentId = snapshot.environmentId
        loadState = .loaded(snapshot)
        stableLoadStateBeforeLoading = loadState
        if switchedRepo {
            if let token = activeConfirmation?.challenge.token {
                consumedConfirmationTokens.insert(token)
            }
            activeConfirmation = nil
            selectedStagePaths.removeAll()
            selectedUnstagePaths.removeAll()
            commitDraft = GitCommitDraft()
            stashMessage = ""
        } else {
            let validUnstaged = Set(snapshot.unstagedFiles.map(\.path))
            let validStaged = Set(snapshot.stagedFiles.map(\.path))
            selectedStagePaths.formIntersection(validUnstaged)
            selectedUnstagePaths.formIntersection(validStaged)
            if let pending = activeConfirmation,
               !pending.branchName.isEmpty,
               pending.branchName != snapshot.currentBranch
            {
                consumedConfirmationTokens.insert(pending.challenge.token)
                activeConfirmation = nil
            }
        }
    }

    private func recordError(_ error: any Error) {
        let domainError: GitWriteDomainError
        if let typed = error as? GitWriteDomainError {
            domainError = typed
        } else {
            domainError = .domain(error.localizedDescription)
        }
        lastError = domainError
        feedback = .error(domainError.localizedDescription)
    }
}
