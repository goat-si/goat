@testable import GoatMobileiOSCore

/// Forward only the common witnesses. GoatCoreClientForwarding would also
/// advertise fleet, routing and artifact support to the code under test.
protocol PreviewBackedTestClient: GoatCoreClientProtocol {
    var preview: PreviewGoatCoreClient { get }
}

extension PreviewBackedTestClient {
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try await preview.loadWorkspaceSnapshot()
    }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        try await preview.selectMachine(id: id)
    }
    func reconnectMachine(id: String) async throws -> MachineSummary {
        try await preview.reconnectMachine(id: id)
    }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try await preview.removeMachine(id: id)
    }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await preview.pairMachine(input: input)
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await preview.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try await preview.searchThreads(query: query)
    }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await preview.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await preview.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await preview.resolveDecision(decisionID: decisionID, action: action)
    }
    func answerDecision(decisionID: String, answer: String) async throws {
        try await preview.answerDecision(decisionID: decisionID, answer: answer)
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await preview.loadThreadDetail(threadID: threadID, machineID: machineID)
    }
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await preview.sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
    }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try await preview.stopThreadRun(threadID: threadID)
    }
    func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        try await preview.dispatchMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration,
            dispatchMode: dispatchMode
        )
    }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        try await preview.resumeThread(threadID: threadID)
    }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        try await preview.startSideChat(threadID: threadID, prompt: prompt)
    }
    func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await preview.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }

    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        try await preview.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await preview.retryOutboxMessage(entryID: entryID)
    }
    func cancelOutboxMessage(entryID: String) async throws {
        try await preview.cancelOutboxMessage(entryID: entryID)
    }

    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await preview.loadLibrarySettings(identity: identity)
    }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await preview.updateNotificationPrivacy(mode)
    }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await preview.updateAppearancePreference(preference)
    }
    func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await preview.clearVolatileCache()
    }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await preview.loadDiffSnapshot(threadID: threadID, scope: scope)
    }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        try await preview.loadDiffFile(threadID: threadID, scope: scope, path: path)
    }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        try await preview.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        try await preview.loadDiffReviewComments(threadID: threadID, path: path)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await preview.loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await preview.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        try await preview.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await preview.searchFiles(threadID: threadID, query: query, limit: limit)
    }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await preview.invalidateFilePath(threadID: threadID, path: path)
    }

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try await preview.loadTerminalSnapshot(threadID: threadID)
    }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await preview.selectTerminalSession(sessionID: sessionID)
    }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        try await preview.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
    }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        try await preview.sendTerminalInput(sessionID: sessionID, input: input)
    }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        try await preview.clearTerminalScrollback(sessionID: sessionID)
    }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await preview.reconnectTerminalSession(sessionID: sessionID)
    }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await preview.closeTerminalSession(sessionID: sessionID)
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        try await preview.loadPullRequests(filter: filter)
    }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        try await preview.loadPullRequestDetail(prID: prID)
    }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await preview.setPullRequestWatched(prID: prID, watched: watched)
    }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        try await preview.performPullRequestAction(prID: prID, action: action)
    }
}

/// Unused operations fail with the original fixture's operation label.
/// Some spies report "unused" and the new-task clients report the full Swift signature.
protocol UnattachedTestClient: GoatCoreClientProtocol {
    func unusedOperation(_ name: String, function: String) -> GoatCoreError
}

extension UnattachedTestClient {
    func unusedOperation(_ name: String, function: String) -> GoatCoreError {
        .coreBindingNotAttached(operation: name)
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        throw unusedOperation("loadWorkspaceSnapshot", function: #function)
    }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        throw unusedOperation("selectMachine", function: #function)
    }
    func reconnectMachine(id: String) async throws -> MachineSummary {
        throw unusedOperation("reconnectMachine", function: #function)
    }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        throw unusedOperation("removeMachine", function: #function)
    }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        throw unusedOperation("pairMachine", function: #function)
    }

    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        throw unusedOperation("launchBotPrompt", function: #function)
    }

    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        throw unusedOperation("searchThreads", function: #function)
    }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        throw unusedOperation("setThreadPinned", function: #function)
    }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        throw unusedOperation("setThreadArchived", function: #function)
    }

    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        throw unusedOperation("resolveDecision", function: #function)
    }
    func answerDecision(decisionID: String, answer: String) async throws {
        throw unusedOperation("answerDecision", function: #function)
    }

    func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        throw unusedOperation("snoozeInboxItem", function: #function)
    }
    func unsnoozeInboxItem(itemID: String) async throws {
        throw unusedOperation("unsnoozeInboxItem", function: #function)
    }
    func markInboxItemRead(itemID: String) async throws {
        throw unusedOperation("markInboxItemRead", function: #function)
    }
    func markAllInboxRead() async throws {
        throw unusedOperation("markAllInboxRead", function: #function)
    }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        throw unusedOperation("loadThreadDetail", function: #function)
    }
    func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        throw unusedOperation("sendMessage", function: #function)
    }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        throw unusedOperation("stopThreadRun", function: #function)
    }
    func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        throw unusedOperation("updateComposerConfiguration", function: #function)
    }

    func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        throw unusedOperation("queueOutboxMessage", function: #function)
    }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        throw unusedOperation("retryOutboxMessage", function: #function)
    }
    func cancelOutboxMessage(entryID: String) async throws {
        throw unusedOperation("cancelOutboxMessage", function: #function)
    }

    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        throw unusedOperation("loadLibrarySettings", function: #function)
    }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        throw unusedOperation("updateNotificationPrivacy", function: #function)
    }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        throw unusedOperation("updateAppearancePreference", function: #function)
    }
    func clearVolatileCache() async throws -> StorageCacheBreakdown {
        throw unusedOperation("clearVolatileCache", function: #function)
    }

    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        throw unusedOperation("loadDiffSnapshot", function: #function)
    }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        throw unusedOperation("loadDiffFile", function: #function)
    }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        throw unusedOperation("toggleDiffFileReviewed", function: #function)
    }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        throw unusedOperation("loadDiffReviewComments", function: #function)
    }

    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        throw unusedOperation("loadFilesSnapshot", function: #function)
    }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        throw unusedOperation("setDirectoryExpanded", function: #function)
    }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult {
        throw unusedOperation("loadFilePreview", function: #function)
    }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        throw unusedOperation("searchFiles", function: #function)
    }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        throw unusedOperation("invalidateFilePath", function: #function)
    }

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        throw unusedOperation("loadTerminalSnapshot", function: #function)
    }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw unusedOperation("selectTerminalSession", function: #function)
    }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem {
        throw unusedOperation("createTerminalSession", function: #function)
    }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        throw unusedOperation("sendTerminalInput", function: #function)
    }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        throw unusedOperation("clearTerminalScrollback", function: #function)
    }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        throw unusedOperation("reconnectTerminalSession", function: #function)
    }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        throw unusedOperation("closeTerminalSession", function: #function)
    }

    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        throw unusedOperation("loadPullRequests", function: #function)
    }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        throw unusedOperation("loadPullRequestDetail", function: #function)
    }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        throw unusedOperation("setPullRequestWatched", function: #function)
    }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        throw unusedOperation("performPullRequestAction", function: #function)
    }
}
