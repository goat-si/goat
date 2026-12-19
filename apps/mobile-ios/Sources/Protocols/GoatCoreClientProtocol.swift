import Foundation

/// Strictly typed async protocol seam decoupling SwiftUI views/ViewModels from `M1-INT` UniFFI bindings
/// (`WorkspaceStoreHandle`, `ConnectionSupervisorHandle`, `ThreadSessionHandle`, `ComposerOutboxHandle`)
/// and `M2-A` `GoatMobileKit`.
public protocol GoatCoreClientProtocol: Sendable {
    // Workspace & Connections
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot
    func selectMachine(id: String) async throws -> WorkspaceSnapshot
    func reconnectMachine(id: String) async throws -> MachineSummary
    func removeMachine(id: String) async throws -> WorkspaceSnapshot
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary

    // Bots
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary

    // Threads (FTS search, filters, pin/archive/unarchive, keyset pagination)
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary

    // Priority Inbox
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws
    func answerDecision(decisionID: String, answer: String) async throws
    func snoozeInboxItem(itemID: String, durationLabel: String) async throws
    func unsnoozeInboxItem(itemID: String) async throws
    func markInboxItemRead(itemID: String) async throws
    func markAllInboxRead() async throws

    // Thread Detail & Composer
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration
    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem
    func cancelOutboxMessage(entryID: String) async throws

    // Library & Settings
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference
    func clearVolatileCache() async throws -> StorageCacheBreakdown

    // M4-A Developer Surfaces (Diff Viewer, Files Browser, Terminal, Pull Requests)
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem]

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem]
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem

    // Host Memory library (Settings lane)
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot
    /// Per environment, legacy Memory protocol support or a GOAT 2 Pen session advertising host_memory
    /// (apps/mobile/src/features/settings/memoryReachability.logic.ts:15-31).
    func loadMemoryReachability() async throws -> [String: Bool]
    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument
    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error>
    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws
    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider]
    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument
    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun]
    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt
    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult
    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult
    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult
    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error>
    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry]
    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult
    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult
    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources
    // Legacy Memory (Settings lane)
    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult
    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding
    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult
    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt
    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt
    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem
    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage
    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage
    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt
    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error>
    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics
    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult
    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage
    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus
    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage
    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error>
    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView
    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView
    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error>
    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws
    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion]
    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult
    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws
    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult
    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView
    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult
    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult
}

public extension GoatCoreClientProtocol {
    /// Convenience overload matching M2-B signature for plain-text sends.
    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        try await sendMessage(threadID: threadID, text: text, attachments: [], configuration: nil)
    }

    /// Convenience overload matching M2-B signature when machine scope is implicit.
    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        try await loadThreadDetail(threadID: threadID, machineID: nil)
    }
}

/// Honest production default used before `M1-INT` UniFFI + `M2-A` `GoatMobileKit` are linked into the app target.
/// Never fakes success: every operation throws `GoatCoreError.coreBindingNotAttached`.
public struct UnconfiguredGoatCoreClient: GoatCoreClientProtocol {
    public init() {}

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot")
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectMachine(\(id))")
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "reconnectMachine(\(id))")
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "removeMachine(\(id))")
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairMachine")
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "launchBotPrompt(\(botID))")
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchThreads")
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "setThreadPinned(\(threadID))")
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "setThreadArchived(\(threadID))")
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveDecision(\(decisionID), \(action.rawValue))")
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "answerDecision(\(decisionID))")
    }

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "snoozeInboxItem(\(itemID))")
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "unsnoozeInboxItem(\(itemID))")
    }

    public func markInboxItemRead(itemID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "markInboxItemRead(\(itemID))")
    }

    public func markAllInboxRead() async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "markAllInboxRead")
    }

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadDetail(\(threadID))")
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendMessage(\(threadID))")
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "stopThreadRun(\(threadID))")
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateComposerConfiguration(\(threadID))")
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        throw GoatCoreError.coreBindingNotAttached(operation: "queueOutboxMessage(\(threadID))")
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "retryOutboxMessage(\(entryID))")
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "cancelOutboxMessage(\(entryID))")
    }

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLibrarySettings")
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateNotificationPrivacy")
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateAppearancePreference")
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearVolatileCache")
    }

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffSnapshot(\(scope.rawValue))")
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffFile(\(path))")
    }

    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "toggleDiffFileReviewed(\(path))")
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDiffReviewComments(\(path))")
    }

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadFilesSnapshot(\(dirPath))")
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "setDirectoryExpanded(\(dirPath))")
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadFilePreview(\(path))")
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchFiles(\(query))")
    }

    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "invalidateFilePath(\(path))")
    }

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadTerminalSnapshot")
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectTerminalSession(\(sessionID))")
    }

    public func createTerminalSession(
        threadID: String?,
        cwd: String?,
        title: String?
    ) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "createTerminalSession")
    }

    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendTerminalInput(\(sessionID))")
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearTerminalScrollback(\(sessionID))")
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "reconnectTerminalSession(\(sessionID))")
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "closeTerminalSession(\(sessionID))")
    }

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequests")
    }

    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDetail(\(prID))")
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "setPullRequestWatched(\(prID))")
    }

    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "performPullRequestAction(\(prID))")
    }
}
