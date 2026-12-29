import Foundation
@testable import GoatMobileiOSCore

final class ControlledGitProgressClient: UnattachedTestClient, @unchecked Sendable {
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

    func unusedOperation(_ name: String, function: String) -> GoatCoreError { unused() }
    private func unused() -> GoatCoreError { .coreBindingNotAttached(operation: "unused") }
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws { throw unused() }
    func unsnoozeInboxItem(itemID: String) async throws { throw unused() }
    func markInboxItemRead(itemID: String) async throws { throw unused() }
    func markAllInboxRead() async throws { throw unused() }
}
