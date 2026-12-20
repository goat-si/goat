import Foundation
@testable import GoatMobileiOSCore

/// Delegating test client around PreviewGoatCoreClient with targeted Memory hooks for review-fix tests.
final class ControlledMemoryTestClient: GoatCoreClientProtocol, @unchecked Sendable {
    let preview: PreviewGoatCoreClient
    private let lock = NSLock()
    var silentSettingsStream: Bool = false
    var stallDreamProviders: Bool = false
    var silentLegacyConversationSettingsStream: Bool = false
    var reachabilityOverride: [String: Bool]?
    var accessSnapshotOverride: [String: GoatCoreLegacyMemoryAccessSnapshot] = [:]
    var deviceIDOverride: String?
    var workspaceSnapshotOverride: WorkspaceSnapshot?
    var newTaskContextOverride: NewTaskContextSnapshot?
    var failNewTaskContext: Bool = false
    var projectsManagerClientOverride: (any ProjectsManagerClient)?
    var syncStatusHandler: (@Sendable (String, GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus)?
    var listLegacyMemoryHandler: (@Sendable (String, GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage)?
    var searchLegacyMemoryHandler: (@Sendable (String, GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage)?
    var upsertLegacyMemoryHandler: (@Sendable (String, GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt)?
    private(set) var subscribeMemoryStatusCallCount: Int = 0
    /// Counts writeMemoryFile calls; a set gate holds each write until the test releases it.
    private(set) var writeMemoryFileCallCount: Int = 0
    var writeMemoryFileGate: (@Sendable () async -> Void)?
    private var settingsContinuations: [AsyncThrowingStream<GoatCoreMemorySettingsState, any Error>.Continuation] = []
    private var accessContinuations: [String: [AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error>.Continuation]] = [:]
    private var legacyConversationSettingsContinuations: [AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error>.Continuation] = []

    init(
        legacyMemoryFixture: PreviewLegacyMemoryFixture = .userAuthored,
        legacyMemoryNow: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.preview = PreviewGoatCoreClient(legacyMemoryFixture: legacyMemoryFixture, legacyMemoryNow: legacyMemoryNow)
    }

    func emitSettings(_ state: GoatCoreMemorySettingsState) {
        let continuations = lock.withLock { settingsContinuations }
        for continuation in continuations { continuation.yield(state) }
    }

    func finishSettingsStream() {
        let continuations = lock.withLock {
            let current = settingsContinuations
            settingsContinuations.removeAll()
            return current
        }
        for continuation in continuations { continuation.finish() }
    }

    func emitAccess(_ snapshot: GoatCoreLegacyMemoryAccessSnapshot, for environmentID: String) {
        let continuations = lock.withLock { () -> [AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error>.Continuation] in
            accessSnapshotOverride[environmentID] = snapshot
            return accessContinuations[environmentID] ?? []
        }
        for continuation in continuations { continuation.yield(snapshot) }
    }

    func emitLegacyConversationSettings(_ settings: GoatCoreLegacyMemoryConversationSettings) {
        let continuations = lock.withLock { legacyConversationSettingsContinuations }
        for continuation in continuations { continuation.yield(settings) }
    }

    // MARK: - Memory Overrides

    func loadMemoryReachability() async throws -> [String: Bool] {
        if let override = reachabilityOverride { return override }
        return try await preview.loadMemoryReachability()
    }

    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        lock.withLock { subscribeMemoryStatusCallCount += 1 }
        let base = try await preview.subscribeMemoryStatus(environmentID: environmentID)
        guard let overrideID = deviceIDOverride else { return base }
        return AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    for try await status in base {
                        let replaced = GoatCoreMemoryLiveStatus(
                            enabled: status.enabled,
                            syncEnabled: status.syncEnabled,
                            deviceId: overrideID,
                            tombstoneCount: status.tombstoneCount,
                            indexError: status.indexError,
                            budget: status.budget,
                            sync: status.sync,
                            semantic: status.semantic,
                            episodicRetention: status.episodicRetention,
                            dreamEnabled: status.dreamEnabled,
                            dreamRequireL1Approval: status.dreamRequireL1Approval,
                            dreamLeaderDevice: status.dreamLeaderDevice,
                            dreamPendingSessions: status.dreamPendingSessions,
                            dreamLastRunAt: status.dreamLastRunAt,
                            dreamStage: status.dreamStage,
                            hasGitDir: status.hasGitDir
                        )
                        continuation.yield(replaced)
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        if silentSettingsStream {
            return AsyncThrowingStream { continuation in
                lock.withLock { settingsContinuations.append(continuation) }
            }
        }
        return try await preview.subscribeMemorySettings(environmentID: environmentID)
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        try await preview.updateMemorySettings(environmentID: environmentID, patch: patch)
    }

    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        if stallDreamProviders {
            try await withTaskCancellationHandler {
                // discipline-allow: test-fixed-sleep Simulates a stalled in-process provider RPC until task cancellation; no child process.
                try await Task.sleep(for: .seconds(30))
            } onCancel: {}
        }
        return try await preview.loadMemoryDreamProviders(environmentID: environmentID)
    }

    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        try await preview.listMemoryFiles(environmentID: environmentID, includeConflicts: includeConflicts)
    }

    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        try await preview.readMemoryFile(environmentID: environmentID, path: path, includeHistory: includeHistory)
    }

    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        let gate = lock.withLock { () -> (@Sendable () async -> Void)? in
            writeMemoryFileCallCount += 1
            return writeMemoryFileGate
        }
        if let gate {
            await gate()
            // A live client's call throws when its task is cancelled.
            try Task.checkCancellation()
        }
        return try await preview.writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
    }

    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        try await preview.removeMemoryFile(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try await preview.forgetMemoryFile(environmentID: environmentID, path: path)
    }

    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try await preview.searchMemory(environmentID: environmentID, query: query)
    }

    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        try await preview.resetBotMemory(environmentID: environmentID, botID: botID)
    }

    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        try await preview.listMemoryHistoryRuns(environmentID: environmentID, limit: limit)
    }

    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        try await preview.loadMemoryEffectivePrompt(environmentID: environmentID)
    }

    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        try await preview.loadMemoryExternalSources(environmentID: environmentID)
    }

    // MARK: - Legacy Memory Forwarding

    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        if let custom = lock.withLock({ accessSnapshotOverride[environmentID] }) {
            return AsyncThrowingStream { continuation in
                self.lock.withLock { self.accessContinuations[environmentID, default: []].append(continuation) }
                continuation.yield(custom)
            }
        }
        return try await preview.subscribeLegacyMemoryAccess(environmentID: environmentID)
    }

    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus {
        if let handler = lock.withLock({ syncStatusHandler }) {
            return try await handler(environmentID, input)
        }
        return try await preview.loadLegacyMemorySyncStatus(environmentID: environmentID, input: input)
    }

    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage {
        if let handler = lock.withLock({ listLegacyMemoryHandler }) {
            return try await handler(environmentID, input)
        }
        return try await preview.listLegacyMemory(environmentID: environmentID, input: input)
    }

    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage {
        if let handler = lock.withLock({ searchLegacyMemoryHandler }) {
            return try await handler(environmentID, input)
        }
        return try await preview.searchLegacyMemory(environmentID: environmentID, input: input)
    }

    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem {
        try await preview.readLegacyMemory(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage {
        try await preview.loadLegacyMemoryHistory(environmentID: environmentID, input: input)
    }

    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage {
        try await preview.readLegacyMemorySource(environmentID: environmentID, input: input)
    }

    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        if let handler = lock.withLock({ upsertLegacyMemoryHandler }) {
            return try await handler(environmentID, input)
        }
        return try await preview.upsertLegacyMemory(environmentID: environmentID, input: input)
    }

    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await preview.forgetLegacyMemory(environmentID: environmentID, input: input)
    }

    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await preview.moveLegacyMemory(environmentID: environmentID, request: request)
    }

    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding {
        try await preview.loadLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }

    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        try await preview.updateLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView {
        try await preview.loadLegacyMemoryHubSettings(environmentID: environmentID)
    }

    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult {
        try await preview.updateLegacyMemoryHubSettings(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await preview.loadLegacyMemoryOwnerPolicy(environmentID: environmentID)
    }

    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await preview.updateLegacyMemoryOwnerPolicy(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics {
        try await preview.loadLegacyMemoryHubDiagnostics(environmentID: environmentID)
    }

    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult {
        try await preview.reconcileLegacyMemoryHub(environmentID: environmentID, input: input)
    }

    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        if lock.withLock({ silentLegacyConversationSettingsStream }) {
            return AsyncThrowingStream { continuation in
                self.lock.withLock { self.legacyConversationSettingsContinuations.append(continuation) }
            }
        }
        return try await preview.subscribeLegacyMemoryConversationSettings(environmentID: environmentID)
    }

    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {
        try await preview.updateLegacyMemoryConversationSettings(environmentID: environmentID, patch: patch)
    }

    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] {
        try await preview.listLegacyMemorySuggestions(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }

    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult {
        try await preview.acceptLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }

    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws {
        try await preview.dismissLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }

    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult {
        try await preview.importLegacyMemory(environmentID: environmentID, input: input)
    }

    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult {
        try await preview.revertLegacyMemoryResolution(environmentID: environmentID, input: input)
    }

    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        try await preview.subscribeLegacyMemoryChanges(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }

    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult {
        try await preview.resetLegacyMemoryReportAttempts(environmentID: environmentID, input: input)
    }

    // MARK: - Non-defaulted Core Protocol Forwarders

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        if let override = lock.withLock({ workspaceSnapshotOverride }) { return override }
        return try await preview.loadWorkspaceSnapshot()
    }
    func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        if lock.withLock({ failNewTaskContext }) {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadNewTaskContext")
        }
        if let override = lock.withLock({ newTaskContextOverride }) { return override }
        return try await preview.loadNewTaskContext()
    }
    var projectsManagerClient: (any ProjectsManagerClient)? {
        if let override = lock.withLock({ projectsManagerClientOverride }) { return override }
        return preview.projectsManagerClient
    }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await preview.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await preview.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await preview.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await preview.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await preview.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await preview.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await preview.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await preview.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await preview.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await preview.answerDecision(decisionID: decisionID, answer: answer) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await preview.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await preview.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await preview.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await preview.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await preview.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await preview.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await preview.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await preview.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await preview.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await preview.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await preview.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await preview.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await preview.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await preview.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await preview.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await preview.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await preview.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await preview.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await preview.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await preview.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await preview.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await preview.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await preview.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await preview.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await preview.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await preview.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await preview.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await preview.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await preview.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await preview.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await preview.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await preview.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await preview.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await preview.performPullRequestAction(prID: prID, action: action) }
}
