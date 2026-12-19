import Foundation
@testable import GoatMobileiOSCore

final class ControlledGitProgressClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var actionContinuation: CheckedContinuation<ThreadGitActionOutcome, any Error>?
    private var actionProgressCallback: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    private var pullContinuation: CheckedContinuation<ThreadGitActionOutcome, any Error>?
    private var statusContinuation: CheckedContinuation<ThreadGitStatusSnapshot, any Error>?
    private var shouldSuspendNextStatusLoad = false
    private var _statusResult: Result<ThreadGitStatusSnapshot, any Error>?
    private var _chromeProjectID: String?

    var statusResult: Result<ThreadGitStatusSnapshot, any Error>? {
        get { lock.withLock { _statusResult } }
        set { lock.withLock { _statusResult = newValue } }
    }

    var chromeProjectID: String? {
        get { lock.withLock { _chromeProjectID } }
        set { lock.withLock { _chromeProjectID = newValue } }
    }

    var hasPendingAction: Bool { lock.withLock { actionContinuation != nil } }
    var hasPendingPull: Bool { lock.withLock { pullContinuation != nil } }
    var hasPendingStatusLoad: Bool { lock.withLock { statusContinuation != nil } }

    func suspendNextStatusLoad() {
        lock.withLock { shouldSuspendNextStatusLoad = true }
    }

    func resumeNextStatusLoad(_ result: Result<ThreadGitStatusSnapshot, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<ThreadGitStatusSnapshot, any Error>? in
            defer { statusContinuation = nil }
            return statusContinuation
        }
        cont?.resume(with: result)
    }

    func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        let suspend = lock.withLock { () -> Bool in
            defer { shouldSuspendNextStatusLoad = false }
            return shouldSuspendNextStatusLoad
        }
        if suspend {
            return try await withCheckedThrowingContinuation { continuation in
                lock.withLock { statusContinuation = continuation }
            }
        }
        guard let result = statusResult else { throw unused() }
        return try result.get()
    }

    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        ThreadChromeSnapshot(threadID: threadID, projectId: chromeProjectID)
    }

    func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        let status = try? statusResult?.get()
        return ThreadReviewSnapshot(
            thread: thread,
            sections: [],
            pendingReviewCommentCount: 0,
            isEnvironmentConnected: true,
            environmentLabel: thread.environmentId,
            gitStatus: status
        )
    }

    func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        try await runThreadGitAction(thread: thread, input: input, onProgress: nil)
    }

    func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    ) async throws -> ThreadGitActionOutcome {
        try await withCheckedThrowingContinuation { continuation in
            lock.withLock {
                actionContinuation = continuation
                actionProgressCallback = onProgress
            }
        }
    }

    @MainActor
    func emitActionProgress(_ event: ThreadGitActionProgressEvent) {
        let callback = lock.withLock { actionProgressCallback }
        callback?(event)
    }

    func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try await withCheckedThrowingContinuation { continuation in
            lock.withLock { pullContinuation = continuation }
        }
    }

    func resumeNextAction(_ result: Result<ThreadGitActionOutcome, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<ThreadGitActionOutcome, any Error>? in
            defer {
                actionContinuation = nil
                actionProgressCallback = nil
            }
            return actionContinuation
        }
        cont?.resume(with: result)
    }

    func resumeNextPull(_ result: Result<ThreadGitActionOutcome, any Error>) {
        let cont = lock.withLock { () -> CheckedContinuation<ThreadGitActionOutcome, any Error>? in
            defer { pullContinuation = nil }
            return pullContinuation
        }
        cont?.resume(with: result)
    }

    private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unused() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
    func reconnectMachine(id: String) async throws -> MachineSummary { throw unused() }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unused() }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unused() }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unused() }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unused() }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unused() }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unused() }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unused() }
    func answerDecision(decisionID: String, answer: String) async throws { throw unused() }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
    func unsnoozeInboxItem(itemID: String) async throws { throw unused() }
    func markInboxItemRead(itemID: String) async throws { throw unused() }
    func markAllInboxRead() async throws { throw unused() }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unused() }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unused() }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unused() }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unused() }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unused() }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unused() }
    func cancelOutboxMessage(entryID: String) async throws { throw unused() }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unused() }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unused() }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unused() }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unused() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unused() }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unused() }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unused() }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unused() }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unused() }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unused() }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unused() }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unused() }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unused() }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { throw unused() }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unused() }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unused() }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unused() }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused() }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused() }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused() }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused() }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused() }
}
