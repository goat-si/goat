import Foundation
@testable import GoatMobileiOSCore

/// Release-safe test fixture implementation of `GoatCoreClientProtocol` supporting deterministic
/// in-flight send pausing and error injection for concurrency tests.
final class TestGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private let inner: PreviewGoatCoreClient
    private var sendGate: CheckedContinuation<Void, Never>?
    private var sendPausedWaiter: CheckedContinuation<Void, Never>?
    private var isSendPaused: Bool = false
    private var resumeRequestedEarly: Bool = false
    var pauseNextSend: Bool = false
    var pauseNextQueueOutbox: Bool = false
    var pauseNextRetryOutbox: Bool = false
    private var composerConfigurationRecords: [ComposerConfiguration] = []
    private var configurationGate: CheckedContinuation<Void, Never>?
    /// Holds the next updateComposerConfiguration call until releaseConfigurationUpdate() (out-of-order tests).
    var pauseNextConfigurationUpdate: Bool = false
    var isConfigurationUpdatePaused: Bool { lock.withLock { configurationGate != nil } }

    func releaseConfigurationUpdate() {
        let gate = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            let current = configurationGate
            configurationGate = nil
            return current
        }
        gate?.resume()
    }
    var recordedComposerConfigurations: [ComposerConfiguration] {
        lock.withLock { composerConfigurationRecords }
    }
    var forcedError: GoatCoreError? {
        get { inner.forcedError }
        set { inner.forcedError = newValue }
    }
    var simulateOfflineForThreadIDs: Set<String> {
        get { inner.simulateOfflineForThreadIDs }
        set { inner.simulateOfflineForThreadIDs = newValue }
    }

    init(snapshot: WorkspaceSnapshot = TestGoatCoreClient.sampleSnapshot, messagesByThreadID: [String: [ThreadMessageItem]]? = nil) {
        self.inner = PreviewGoatCoreClient(
            snapshot: snapshot,
            page2Threads: [],
            messagesByThreadID: messagesByThreadID ?? [
                "thr-ios-scaffold": [
                    ThreadMessageItem(
                        id: "msg-1",
                        role: .user,
                        authorLabel: "You",
                        body: "Verify 0xdead10cc quiesce and ProMotion 120Hz feed anchor.",
                        timestampLabel: "12:41",
                        isStreaming: false
                    ),
                    ThreadMessageItem(
                        id: "msg-2",
                        role: .assistant,
                        authorLabel: "Build Bot",
                        body: "SQLite WAL quiesce verified across 50 background/foreground cycles with zero open handles.",
                        timestampLabel: "12:42",
                        isStreaming: false
                    ),
                ],
            ]
        )
    }

    static var sampleSnapshot: WorkspaceSnapshot {
        let primaryMachine = MachineSummary(
            id: "mac-studio",
            name: "mac-studio",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 3
        )
        let secondaryMachine = MachineSummary(
            id: "cc-linux-01",
            name: "cc-linux-01",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 1
        )
        return WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: primaryMachine,
            machines: [primaryMachine, secondaryMachine],
            bots: [
                BotRosterItem(
                    id: "bot-main",
                    name: "GOAT",
                    roleSummary: "Coordinating native iOS M2-B scaffold",
                    machineID: "mac-studio",
                    activityState: .working,
                    needsYou: true,
                    unreadCount: 1,
                    activeThreadID: "thr-ios-scaffold"
                ),
            ],
            threads: [
                ThreadSummary(
                    id: "thr-ios-scaffold",
                    title: "M2-B SwiftUI Preview App Scaffold",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "SQLite WAL quiesce verified across 50 cycles.",
                    runState: .running,
                    unreadCount: 1,
                    isPinned: true
                ),
                ThreadSummary(
                    id: "thr-keychain",
                    title: "Keychain Cutover Contract",
                    projectName: "goat",
                    machineName: "mac-studio",
                    previewText: "Protected data gate ready for iOS 18.",
                    runState: .needsApproval,
                    unreadCount: 0,
                    isPinned: false
                ),
            ],
            inboxItems: [
                InboxDecisionItem(
                    id: "dec-1",
                    threadID: "thr-keychain",
                    kind: .approval,
                    title: "Approve production signing verification",
                    summary: "Confirm U9ATA49N28 Keychain access group configuration.",
                    requiresBiometricApproval: true,
                    machineID: "mac-studio"
                ),
            ],
            librarySections: [
                LibrarySectionSummary(
                    id: "notes",
                    title: "Notes",
                    subtitle: "Workspace markdown notes",
                    sfSymbol: "doc.text",
                    itemCount: 12
                ),
            ]
        )
    }

    func waitUntilSendPaused() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let alreadyPaused = lock.withLock { () -> Bool in
                if isSendPaused { return true }
                sendPausedWaiter = continuation
                return false
            }
            if alreadyPaused {
                continuation.resume()
            }
        }
    }

    func resumePausedSend() {
        let cont = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            if let current = sendGate {
                sendGate = nil
                isSendPaused = false
                return current
            }
            resumeRequestedEarly = true
            return nil
        }
        cont?.resume()
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try await inner.loadWorkspaceSnapshot()
    }

    /// Runs before selectMachine answers, so a test can hold the response in flight.
    var beforeSelectMachineResponse: (@Sendable () async -> Void)?

    func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        let next = try await inner.selectMachine(id: id)
        await beforeSelectMachineResponse?()
        return next
    }

    /// Machines asked to reconnect, in order.
    private(set) var reconnectedMachineIDs: [String] = []

    func reconnectMachine(id: String) async throws -> MachineSummary {
        reconnectedMachineIDs.append(id)
        return try await inner.reconnectMachine(id: id)
    }

    func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try await inner.removeMachine(id: id)
    }

    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await inner.pairMachine(input: input)
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await inner.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try await inner.searchThreads(query: query)
    }

    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await inner.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }

    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await inner.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        lock.withLock { _resolvedDecisions.append(RecordedDecision(decisionID: decisionID, action: action)) }
        try await inner.resolveDecision(decisionID: decisionID, action: action)
    }

    func answerDecision(decisionID: String, answer: String) async throws {
        try await inner.answerDecision(decisionID: decisionID, answer: answer)
    }

    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        lock.withLock { _answeredDecisions.append(RecordedAnswers(decisionID: decisionID, answers: answers)) }
        try await inner.answerDecision(decisionID: decisionID, answers: answers)
    }

    func dismissDecisionQuestion(decisionID: String) async throws {
        lock.withLock { _dismissedDecisionIDs.append(decisionID) }
        try await inner.dismissDecisionQuestion(decisionID: decisionID)
    }

    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        try await inner.loadKeptItemOutput(threadID: threadID, itemID: itemID)
    }

    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try await inner.loadWorkspaceMedia(threadID: threadID, path: path)
    }

    var canLoadWorkspaceMedia: Bool { inner.canLoadWorkspaceMedia }

    struct RecordedDecision: Equatable { let decisionID: String; let action: InboxDecisionAction }
    struct RecordedAnswers: Equatable { let decisionID: String; let answers: [String: ThreadUserInputAnswer] }
    private var _resolvedDecisions: [RecordedDecision] = []
    private var _answeredDecisions: [RecordedAnswers] = []
    private var _dismissedDecisionIDs: [String] = []
    /// Every decision call the client received, in order.
    var resolvedDecisions: [RecordedDecision] { lock.withLock { _resolvedDecisions } }
    var answeredDecisions: [RecordedAnswers] { lock.withLock { _answeredDecisions } }
    var dismissedDecisionIDs: [String] { lock.withLock { _dismissedDecisionIDs } }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let error = lock.withLock({ _detailLoadError }) { throw error }
        if let frozen = frozenThreadDetail { return frozen }
        return try await inner.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    private var _detailLoadError: (any Error)?
    /// Makes every `loadThreadDetail` throw this error (a cancelled request, a real failure).
    var detailLoadError: (any Error)? {
        get { lock.withLock { _detailLoadError } }
        set { lock.withLock { _detailLoadError = newValue } }
    }

    private var _frozenThreadDetail: ThreadDetailSnapshot?
    /// When set, every thread load returns this snapshot, as a host whose update lags behind an accepted answer would.
    var frozenThreadDetail: ThreadDetailSnapshot? {
        get { lock.withLock { _frozenThreadDetail } }
        set { lock.withLock { _frozenThreadDetail = newValue } }
    }

    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        let shouldPause = lock.withLock { () -> Bool in
            if pauseNextSend {
                pauseNextSend = false
                return true
            }
            return false
        }
        if shouldPause {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                let (resumeImmediately, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                    let w = sendPausedWaiter
                    sendPausedWaiter = nil
                    if resumeRequestedEarly {
                        resumeRequestedEarly = false
                        isSendPaused = false
                        return (true, w)
                    }
                    isSendPaused = true
                    sendGate = continuation
                    return (false, w)
                }
                waiter?.resume()
                if resumeImmediately {
                    continuation.resume()
                }
            }
        }
        return try await inner.sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
    }

    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try await inner.stopThreadRun(threadID: threadID)
    }

    func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        // Route through this double's pause-gated sendMessage so send-race tests keep their gate.
        let message = try await sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
        let detail = try await inner.loadThreadDetail(threadID: threadID, machineID: nil)
        return ComposerDispatchResult(message: message, runState: detail.runState)
    }

    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        try await inner.resumeThread(threadID: threadID)
    }

    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        try await inner.startSideChat(threadID: threadID, prompt: prompt)
    }

    func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        let shouldPause = lock.withLock { () -> Bool in
            let pause = pauseNextConfigurationUpdate
            pauseNextConfigurationUpdate = false
            return pause
        }
        if shouldPause {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                lock.withLock { configurationGate = continuation }
            }
        }
        lock.withLock { composerConfigurationRecords.append(configuration) }
        return try await inner.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }

    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        let shouldPause = lock.withLock { () -> Bool in
            if pauseNextQueueOutbox {
                pauseNextQueueOutbox = false
                return true
            }
            return false
        }
        if shouldPause {
            await pauseAtGate()
        }
        return try await inner.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }

    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        let shouldPause = lock.withLock { () -> Bool in
            if pauseNextRetryOutbox {
                pauseNextRetryOutbox = false
                return true
            }
            return false
        }
        if shouldPause {
            await pauseAtGate()
        }
        return try await inner.retryOutboxMessage(entryID: entryID)
    }

    private func pauseAtGate() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let (resumeImmediately, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                let w = sendPausedWaiter
                sendPausedWaiter = nil
                if resumeRequestedEarly {
                    resumeRequestedEarly = false
                    isSendPaused = false
                    return (true, w)
                }
                isSendPaused = true
                sendGate = continuation
                return (false, w)
            }
            waiter?.resume()
            if resumeImmediately {
                continuation.resume()
            }
        }
    }

    func cancelOutboxMessage(entryID: String) async throws {
        try await inner.cancelOutboxMessage(entryID: entryID)
    }

    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await inner.loadLibrarySettings(identity: identity)
    }

    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await inner.updateNotificationPrivacy(mode)
    }

    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await inner.updateAppearancePreference(preference)
    }

    func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await inner.clearVolatileCache()
    }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await inner.loadDiffSnapshot(threadID: threadID, scope: scope)
    }

    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        try await inner.loadDiffFile(threadID: threadID, scope: scope, path: path)
    }

    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        try await inner.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }

    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        try await inner.loadDiffReviewComments(threadID: threadID, path: path)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await inner.loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }

    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await inner.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }

    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        try await inner.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }

    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await inner.searchFiles(threadID: threadID, query: query, limit: limit)
    }

    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await inner.invalidateFilePath(threadID: threadID, path: path)
    }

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
        try await inner.sendTerminalInput(sessionID: sessionID, input: input)
    }

    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        try await inner.clearTerminalScrollback(sessionID: sessionID)
    }

    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await inner.reconnectTerminalSession(sessionID: sessionID)
    }

    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await inner.closeTerminalSession(sessionID: sessionID)
    }

    /// Filesystem read grant reported to the Files viewers (`canReadFiles`); tests turn it off.
    var fileReadAllowed = true

    func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        try await inner.fileKind(scope: scope, path: path)
    }

    func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        try await inner.loadFileContent(scope: scope, path: path)
    }

    /// Makes `fileAssetURL` fail while the other file calls succeed.
    var failsAssetURL = false
    /// Holds `fileAssetURL` until `releaseAssetURL()`.
    var holdsAssetURL = false
    private var heldAssetURLs: [CheckedContinuation<Void, Never>] = []
    var hasHeldAssetURL: Bool { !heldAssetURLs.isEmpty }

    func releaseAssetURL() {
        let held = heldAssetURLs
        heldAssetURLs = []
        held.forEach { $0.resume() }
    }

    func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        if holdsAssetURL { await withCheckedContinuation { heldAssetURLs.append($0) } }
        if failsAssetURL { throw GoatCoreError.rpcFailure(message: "asset URL unavailable") }
        return try await inner.fileAssetURL(scope: scope, path: path)
    }

    func canReadFiles(scope: FilesScope) async throws -> Bool {
        fileReadAllowed
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        try await inner.loadPullRequests(filter: filter)
    }

    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        try await inner.loadPullRequestDetail(prID: prID)
    }

    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await inner.setPullRequestWatched(prID: prID, watched: watched)
    }

    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        try await inner.performPullRequestAction(prID: prID, action: action)
    }
}

/// Collects what `WorkspaceViewModel.reportFailure` receives, as "operation: message".
@MainActor
final class WorkspaceFailureRecorder {
    private(set) var entries: [String] = []

    func attach(to workspace: WorkspaceViewModel) {
        workspace.reportFailure = { [weak self] operation, error in
            self?.entries.append("\(operation): \(error.localizedDescription)")
        }
    }
}

extension PreviewGoatCoreClient {
    /// The preview threads carry pending questions, and a pending question hides the composer so nothing sends from it
    /// (RN composerSlotHidden). Tests about sending settle them first; the questions stay in the feed, answered.
    @discardableResult
    func settlingPendingQuestions() -> PreviewGoatCoreClient {
        lock.withLock {
            let pending = messagesByThreadID.values.joined().compactMap(\.askRequest).filter { $0.answeredText == nil }
            for ask in pending { markInlineAskAnswered(decisionID: ask.decisionID, answer: "Answered") }
        }
        return self
    }
}
