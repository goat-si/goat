import Foundation
import Observation

/// ViewModel for `GitCommitSheetView` (RN `GitCommitSheet.tsx`, pass-2 U5-33).
@MainActor
@Observable
public final class GitCommitViewModel {
    public let thread: GoatThreadRef
    private let client: any GoatCoreClientProtocol
    public let feedbackStore: ThreadGitActionFeedbackStore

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
        self.status = initialStatus
    }

    public var branchSubtitle: String {
        status?.refName ?? "(detached HEAD)"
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
        let ins = ThreadGitActionsLogic.formatDiffCount(selectedInsertions)
        let del = ThreadGitActionsLogic.formatDiffCount(selectedDeletions)
        return "\(selectedFiles.count) of \(allFiles.count) selected · +\(ins) −\(del)"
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
            status = try await client.loadThreadGitStatus(thread: thread)
            loadErrorMessage = nil
            allowsLoadRetry = true
        } catch {
            loadErrorMessage = error.localizedDescription
            allowsLoadRetry = !ThreadGitPullRequestRouting.isUnattachedClientError(error)
        }
        isLoading = false
    }

    /// Submits a commit. Returns `true` on success (caller dismisses sheet); on failure, records
    /// error in `feedbackStore` and preserves `commitMessage` so the user can edit & retry.
    @discardableResult
    public func submitCommit(featureBranch: Bool) async -> Bool {
        guard featureBranch ? canCommitOnNewBranch : canCommit else { return false }
        isBusy = true
        defer { isBusy = false }
        let token = feedbackStore.beginRunning(
            label: ThreadGitActionFeedbackStore.runningLabel(for: .commit),
            for: thread
        )

        let message = trimmedMessage.isEmpty ? nil : trimmedMessage
        let hasExcludedFiles = selectedFiles.count < allFiles.count
        let filePaths = hasExcludedFiles ? selectedFiles.map(\.path) : nil
        let request = ThreadGitActionRequest(
            action: .commit,
            commitMessage: message,
            featureBranch: featureBranch,
            filePaths: filePaths
        )

        do {
            let outcome = try await client.runThreadGitAction(
                thread: thread,
                input: request,
                onProgress: { [feedbackStore, thread] event in
                    feedbackStore.applyProgressEvent(event, for: thread, actionToken: token)
                }
            )
            status = outcome.updatedStatus
            let title = outcome.summary.trimmingCharacters(in: .whitespacesAndNewlines)
            feedbackStore.recordSuccess(
                title: title.isEmpty ? "Committed changes" : title,
                description: outcome.description,
                prUrl: outcome.prURL,
                for: thread,
                actionToken: token
            )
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
