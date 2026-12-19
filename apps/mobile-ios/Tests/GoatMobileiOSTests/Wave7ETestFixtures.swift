import Foundation
@testable import GoatMobileiOSCore

final class AsyncPauseGate: @unchecked Sendable {
    private let lock = NSLock()
    private var shouldPause = false
    private var isPaused = false
    private var resumeEarly = false
    private var pauseContinuation: CheckedContinuation<Void, Never>?

    func arm() {
        lock.withLock {
            shouldPause = true
            isPaused = false
            resumeEarly = false
        }
    }

    func pauseIfArmed() async {
        let active = lock.withLock { () -> Bool in
            if shouldPause {
                shouldPause = false
                return true
            }
            return false
        }
        guard active else { return }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            let resumeNow = lock.withLock { () -> Bool in
                if resumeEarly {
                    resumeEarly = false
                    isPaused = false
                    return true
                }
                isPaused = true
                pauseContinuation = cont
                return false
            }
            if resumeNow {
                cont.resume()
            }
        }
    }

    func waitUntilPaused(timeoutMs: UInt64) async -> Bool {
        let deadlineNs = DispatchTime.now().uptimeNanoseconds &+ (timeoutMs &* 1_000_000)
        while true {
            if lock.withLock({ isPaused }) {
                return true
            }
            if DispatchTime.now().uptimeNanoseconds >= deadlineNs {
                return false
            }
            await Task.yield()
        }
    }

    func resume() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let current = pauseContinuation {
                pauseContinuation = nil
                isPaused = false
                return current
            }
            resumeEarly = true
            return nil
        }
        cont?.resume()
    }
}

final class Wave7EControlledDevClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private let inner = PreviewGoatCoreClient()
    private let terminalInputGate = AsyncPauseGate()
    private let terminalClearGate = AsyncPauseGate()
    private let filePreviewGate = AsyncPauseGate()
    private let fileSearchGate = AsyncPauseGate()
    private let diffFileGate = AsyncPauseGate()
    private let diffToggleReviewedGate = AsyncPauseGate()
    private let prListGate = AsyncPauseGate()
    private let prDetailGate = AsyncPauseGate()
    private let prActionGate = AsyncPauseGate()

    private var _recordedTerminalInputs: [String] = []
    private var _failDiffReviewComments = false
    private var _failNextDiffFileLoad = false
    private var _failNextTerminalInput = false
    private var _failNextFileSearch = false

    var recordedTerminalInputs: [String] {
        lock.withLock { _recordedTerminalInputs }
    }

    func prepareReconnectingTerminal() {
        inner.lock.withLock {
            let old = inner.devSurfaces.terminalSessions[1]
            inner.devSurfaces.terminalSessions[1] = TerminalSessionItem(
                sessionID: old.sessionID, environmentID: old.environmentID, threadID: old.threadID,
                cwd: old.cwd, status: .reconnecting, dimensions: old.dimensions,
                metadata: old.metadata, reconnectGeneration: old.reconnectGeneration,
                cursor: old.cursor, outputLines: old.outputLines)
            inner.devSurfaces.activeTerminalSessionID = old.sessionID
        }
    }

    var failDiffReviewComments: Bool {
        get { lock.withLock { _failDiffReviewComments } }
        set { lock.withLock { _failDiffReviewComments = newValue } }
    }

    var failNextDiffFileLoad: Bool {
        get { lock.withLock { _failNextDiffFileLoad } }
        set { lock.withLock { _failNextDiffFileLoad = newValue } }
    }

    var failNextTerminalInput: Bool {
        get { lock.withLock { _failNextTerminalInput } }
        set { lock.withLock { _failNextTerminalInput = newValue } }
    }

    var failNextFileSearch: Bool {
        get { lock.withLock { _failNextFileSearch } }
        set { lock.withLock { _failNextFileSearch = newValue } }
    }

    func pauseNextTerminalInput() { terminalInputGate.arm() }
    func waitUntilTerminalInputPaused(timeoutMs: UInt64) async -> Bool { await terminalInputGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedTerminalInput() { terminalInputGate.resume() }

    func pauseNextTerminalClear() { terminalClearGate.arm() }
    func waitUntilTerminalClearPaused(timeoutMs: UInt64) async -> Bool { await terminalClearGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedTerminalClear() { terminalClearGate.resume() }

    func pauseNextFilePreview() { filePreviewGate.arm() }
    func waitUntilFilePreviewPaused(timeoutMs: UInt64) async -> Bool { await filePreviewGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedFilePreview() { filePreviewGate.resume() }

    func pauseNextFileSearch() { fileSearchGate.arm() }
    func waitUntilFileSearchPaused(timeoutMs: UInt64) async -> Bool { await fileSearchGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedFileSearch() { fileSearchGate.resume() }

    func pauseNextDiffFileLoad() { diffFileGate.arm() }
    func waitUntilDiffFileLoadPaused(timeoutMs: UInt64) async -> Bool { await diffFileGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedDiffFileLoad() { diffFileGate.resume() }

    func pauseNextDiffToggleReviewed() { diffToggleReviewedGate.arm() }
    func waitUntilDiffToggleReviewedPaused(timeoutMs: UInt64) async -> Bool { await diffToggleReviewedGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedDiffToggleReviewed() { diffToggleReviewedGate.resume() }

    func pauseNextPrListLoad() { prListGate.arm() }
    func waitUntilPrListLoadPaused(timeoutMs: UInt64) async -> Bool { await prListGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrListLoad() { prListGate.resume() }

    func pauseNextPrDetailLoad() { prDetailGate.arm() }
    func waitUntilPrDetailLoadPaused(timeoutMs: UInt64) async -> Bool { await prDetailGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrDetailLoad() { prDetailGate.resume() }

    func pauseNextPrAction() { prActionGate.arm() }
    func waitUntilPrActionPaused(timeoutMs: UInt64) async -> Bool { await prActionGate.waitUntilPaused(timeoutMs: timeoutMs) }
    func resumePausedPrAction() { prActionGate.resume() }

    func installMultiPageFile(path: String, totalLines: Int) {
        let lines = (1...totalLines).map { FileLineItem(lineNumber: $0, text: "line \($0)") }
        let meta = FilePreviewMetaItem(
            path: path,
            totalBytes: UInt64(totalLines * 12),
            totalLines: totalLines,
            isBinary: false,
            truncated: totalLines > 200
        )
        let slice = FileLineSliceItem(
            path: path,
            startLine: 1,
            endLine: totalLines,
            totalLines: totalLines,
            isBinary: false,
            hasMore: false,
            lines: lines
        )
        inner.lock.withLock {
            inner.devSurfaces.filePreviews[path] = FilePreviewResult(meta: meta, slice: slice, syntaxHint: "text")
        }
    }

    // MARK: - Forwarding + Gated Overrides

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await inner.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await inner.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await inner.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await inner.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await inner.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await inner.resolveDecision(decisionID: decisionID, action: action)
    }
    func answerDecision(decisionID: String, answer: String) async throws {
        try await inner.answerDecision(decisionID: decisionID, answer: answer)
    }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await inner.loadThreadDetail(threadID: threadID, machineID: machineID)
    }
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await inner.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration)
    }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult {
        ComposerDispatchResult(message: try await sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration), runState: .idle)
    }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await inner.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await inner.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration {
        try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry {
        try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await inner.retryOutboxMessage(entryID: entryID)
    }
    func cancelOutboxMessage(entryID: String) async throws { try await inner.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await inner.loadLibrarySettings(identity: identity)
    }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await inner.updateNotificationPrivacy(mode)
    }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await inner.updateAppearancePreference(preference)
    }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await inner.clearVolatileCache() }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await inner.loadDiffSnapshot(threadID: threadID, scope: scope)
    }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextDiffFileLoad {
                _failNextDiffFileLoad = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Diff file reload failed")
        }
        let result = try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path)
        await diffFileGate.pauseIfArmed()
        return result
    }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        await diffToggleReviewedGate.pauseIfArmed()
        return try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        if failDiffReviewComments {
            throw GoatCoreError.rpcFailure(message: "Review comment service unreachable")
        }
        return try await inner.loadDiffReviewComments(threadID: threadID, path: path)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        await filePreviewGate.pauseIfArmed()
        return try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        await fileSearchGate.pauseIfArmed()
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextFileSearch {
                _failNextFileSearch = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "File search backend unavailable")
        }
        return try await inner.searchFiles(threadID: threadID, query: query, limit: limit)
    }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await inner.invalidateFilePath(threadID: threadID, path: path)
    }

    func terminalAccess(environmentID: String) async throws -> TerminalAccess { try await inner.terminalAccess(environmentID: environmentID) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try await inner.loadTerminalSnapshot(threadID: threadID)
    }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await inner.selectTerminalSession(sessionID: sessionID)
    }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        try await inner.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
    }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        await terminalInputGate.pauseIfArmed()
        let shouldFail = lock.withLock { () -> Bool in
            if _failNextTerminalInput {
                _failNextTerminalInput = false
                return true
            }
            return false
        }
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Terminal write failed")
        }
        lock.withLock { _recordedTerminalInputs.append(input) }
        return try await inner.sendTerminalInput(sessionID: sessionID, input: input)
    }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        await terminalClearGate.pauseIfArmed()
        return try await inner.clearTerminalScrollback(sessionID: sessionID)
    }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await inner.reconnectTerminalSession(sessionID: sessionID)
    }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await inner.closeTerminalSession(sessionID: sessionID)
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        await prListGate.pauseIfArmed()
        return try await inner.loadPullRequests(filter: filter)
    }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        await prDetailGate.pauseIfArmed()
        return try await inner.loadPullRequestDetail(prID: prID)
    }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await inner.setPullRequestWatched(prID: prID, watched: watched)
    }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        await prActionGate.pauseIfArmed()
        return try await inner.performPullRequestAction(prID: prID, action: action)
    }
}
