import Foundation
import Observation

/// ViewModel for `GitCommitSheetView` (RN `GitCommitSheet.tsx`, pass-2 U5-33).
@MainActor
@Observable
public final class GitCommitViewModel {
    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore
    public let gitWriteStore: RustGitWriteStoreBridge

    public private(set) var status: ThreadGitStatusSnapshot?
    public private(set) var isLoading = false
    public private(set) var isBusy = false
    public private(set) var loadErrorMessage: String?
    public private(set) var allowsLoadRetry = true

    public var commitMessage: String = ""
    public private(set) var excludedFilePaths: Set<String> = []

    public init(
        thread: GoatThreadRef,
        client: any GoatCoreClientProtocol,
        feedbackStore: ThreadGitActionFeedbackStore = .shared,
        initialStatus: ThreadGitStatusSnapshot? = nil
    ) {
        self.thread = thread
        self.client = client
        self.feedbackStore = feedbackStore
        self.gitWriteStore = RustGitWriteStoreBridge(
            environmentID: thread.environmentId,
            repoPath: initialStatus?.worktreePath ?? "."
        )
        self.status = initialStatus
        self.gitWriteStore.applySnapshot(status: initialStatus)
    }

    public var branchSubtitle: String {
        localizedBranchSubtitle()
    }

    public func localizedBranchSubtitle(locale: Locale = GoatL10n.activeLocale) -> String {
        status?.refName ?? GitL10n.detachedHeadParenthesized(locale: locale)
    }

    public var isDefaultRef: Bool {
        status?.isDefaultRef ?? false
    }

    public var canWriteSourceControl: Bool {
        status?.capabilities.canWriteSourceControl ?? false
    }

    public var canChangeThreadBranch: Bool {
        status?.capabilities.canChangeThreadBranch ?? false
    }

    public var gitTextGenerationAvailable: Bool {
        status?.capabilities.gitTextGenerationAvailable ?? false
    }

    public var allFiles: [ThreadGitWorkingTreeFile] {
        status?.workingTreeFiles ?? []
    }

    public var selectedFiles: [ThreadGitWorkingTreeFile] {
        allFiles.filter { !excludedFilePaths.contains($0.path) }
    }

    public var allSelected: Bool {
        selectedFiles.count == allFiles.count
    }

    public var noneSelected: Bool {
        selectedFiles.isEmpty
    }

    public var selectedInsertions: Int {
        selectedFiles.reduce(0) { $0 + $1.insertions }
    }

    public var selectedDeletions: Int {
        selectedFiles.reduce(0) { $0 + $1.deletions }
    }

    public var trimmedMessage: String {
        commitMessage.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public var selectionSummaryText: String {
        localizedSelectionSummaryText()
    }

    public func localizedSelectionSummaryText(locale: Locale = GoatL10n.activeLocale) -> String {
        let ins = ThreadGitActionsLogic.formatDiffCount(selectedInsertions)
        let del = ThreadGitActionsLogic.formatDiffCount(selectedDeletions)
        return GitL10n.selectionSummary(
            selectedCount: selectedFiles.count,
            totalCount: allFiles.count,
            insertions: ins,
            deletions: del,
            locale: locale
        )
    }

    public var canCommit: Bool {
        canWriteSourceControl
            && !noneSelected
            && !isBusy
            && (gitTextGenerationAvailable || !trimmedMessage.isEmpty)
    }

    public var canCommitOnNewBranch: Bool {
        canWriteSourceControl
            && canChangeThreadBranch
            && !noneSelected
            && !isBusy
            && (gitTextGenerationAvailable || !trimmedMessage.isEmpty)
    }

    public func isFileIncluded(_ path: String) -> Bool {
        !excludedFilePaths.contains(path)
    }

    public func toggleFile(_ path: String) {
        if excludedFilePaths.contains(path) {
            excludedFilePaths.remove(path)
        } else {
            excludedFilePaths.insert(path)
        }
    }

    public func toggleSelectAll() {
        if allSelected {
            for file in allFiles {
                excludedFilePaths.insert(file.path)
            }
        } else {
            excludedFilePaths.removeAll()
        }
    }

    public func load() async {
        if status == nil {
            isLoading = true
        }
        loadErrorMessage = nil
        allowsLoadRetry = true
        do {
            let loaded = try await client.loadThreadGitStatus(thread: thread)
            status = loaded
            gitWriteStore.applySnapshot(status: loaded)
            loadErrorMessage = nil
            allowsLoadRetry = true
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoading = false
    }

    /// Submits a commit. Validates selected paths & commit draft through Rust `GitWriteStoreHandle`,
    /// returns `true` on success, and preserves `commitMessage` on failure.
    @discardableResult
    public func submitCommit(featureBranch: Bool) async -> Bool {
        guard featureBranch ? canCommitOnNewBranch : canCommit else { return false }
        gitWriteStore.applySnapshot(status: status)
        let selectedPaths = selectedFiles.map(\.path)
        do {
            // Only pass non-glob paths to Rust's strict pathspec validator so valid repo paths
            // like Next.js/SvelteKit `app/users/[id]/page.tsx` are never blocked from committing.
            let pathspecSafePaths = selectedPaths.filter { !$0.contains(where: { "*?[".contains($0) }) }
            if !pathspecSafePaths.isEmpty {
                _ = try gitWriteStore.validateStagePaths(pathspecSafePaths)
            }
            if !trimmedMessage.isEmpty || !gitTextGenerationAvailable {
                let lines = trimmedMessage.split(separator: "\n", maxSplits: 1, omittingEmptySubsequences: false)
                let subject = lines.first.map(String.init) ?? trimmedMessage
                let body = lines.count > 1 ? String(lines[1]) : ""
                _ = try gitWriteStore.validateCommitDraft(subject: subject, body: body, amend: false)
            }
        } catch {
            feedbackStore.recordFailure(
                title: ThreadGitActionFeedbackStore.defaultFailureTitle,
                description: error.localizedDescription,
                for: thread
            )
            return false
        }

        isBusy = true
        defer { isBusy = false }
        let message = trimmedMessage.isEmpty ? nil : trimmedMessage
        let hasExcludedFiles = selectedFiles.count < allFiles.count
        let request = ThreadGitActionRequest(
            action: .commit,
            commitMessage: message,
            featureBranch: featureBranch,
            filePaths: hasExcludedFiles ? selectedPaths : nil
        )
        guard let outcome = await feedbackStore.runTrackedAction(
            client: client,
            thread: thread,
            input: request,
            fallbackSuccessTitle: GitL10n.committedChanges()
        ) else {
            return false
        }
        status = outcome.updatedStatus
        gitWriteStore.applySnapshot(status: outcome.updatedStatus)
        return true
    }
}
