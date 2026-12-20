import Foundation

/// Honest production default used before `M1-INT` UniFFI + `M2-A` `GoatMobileKit` are linked into the app target.
/// Never fakes success: every operation throws `GoatCoreError.coreBindingNotAttached`.
public struct UnconfiguredGoatCoreClient: GoatCoreClientProtocol {
    public init() {}

    private func unattached<T>(_ operation: String) throws -> T {
        throw GoatCoreError.coreBindingNotAttached(operation: operation)
    }

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try unattached("loadWorkspaceSnapshot") }
    public func selectMachine(id: String) async throws -> WorkspaceSnapshot { try unattached("selectMachine(\(id))") }
    public func reconnectMachine(id: String) async throws -> MachineSummary { try unattached("reconnectMachine(\(id))") }
    public func removeMachine(id: String) async throws -> WorkspaceSnapshot { try unattached("removeMachine(\(id))") }
    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try unattached("pairMachine") }
    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try unattached("launchBotPrompt(\(botID))") }
    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try unattached("searchThreads") }
    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try unattached("setThreadPinned(\(threadID))") }
    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try unattached("setThreadArchived(\(threadID))") }
    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try unattached("resolveDecision(\(decisionID), \(action.rawValue))") as Void }
    public func answerDecision(decisionID: String, answer: String) async throws { try unattached("answerDecision(\(decisionID))") as Void }
    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try unattached("loadThreadDetail(\(threadID))") }
    public func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try unattached("sendMessage(\(threadID))") }
    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try unattached("stopThreadRun(\(threadID))") }
    public func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try unattached("dispatchMessage(\(threadID))") }
    public func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try unattached("updateComposerConfiguration(\(threadID))") }
    public func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try unattached("queueOutboxMessage(\(threadID))") }
    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try unattached("retryOutboxMessage(\(entryID))") }
    public func cancelOutboxMessage(entryID: String) async throws { try unattached("cancelOutboxMessage(\(entryID))") as Void }
    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try unattached("loadLibrarySettings") }
    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try unattached("updateNotificationPrivacy") }
    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try unattached("updateAppearancePreference") }
    public func clearVolatileCache() async throws -> StorageCacheBreakdown { try unattached("clearVolatileCache") }
    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try unattached("loadDiffSnapshot(\(scope.rawValue))") }
    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try unattached("loadDiffFile(\(path))") }
    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try unattached("toggleDiffFileReviewed(\(path))") }
    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try unattached("loadDiffReviewComments(\(path))") }
    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try unattached("loadFilesSnapshot(\(dirPath))") }
    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try unattached("setDirectoryExpanded(\(dirPath))") }
    public func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try unattached("loadFilePreview(\(path))") }
    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try unattached("searchFiles(\(query))") }
    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try unattached("invalidateFilePath(\(path))") }
    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try unattached("loadTerminalSnapshot") }
    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try unattached("selectTerminalSession(\(sessionID))") }
    public func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try unattached("createTerminalSession") }
    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try unattached("sendTerminalInput(\(sessionID))") }
    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try unattached("clearTerminalScrollback(\(sessionID))") }
    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try unattached("reconnectTerminalSession(\(sessionID))") }
    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try unattached("closeTerminalSession(\(sessionID))") }
    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try unattached("loadPullRequests") }
    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try unattached("loadPullRequestDetail(\(prID))") }
    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try unattached("setPullRequestWatched(\(prID))") }
    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try unattached("performPullRequestAction(\(prID))") }
}
