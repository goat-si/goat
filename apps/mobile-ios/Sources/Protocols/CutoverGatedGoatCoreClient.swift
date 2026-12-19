import Foundation

/// Client wrapper enforcing `BootstrapCutoverGate` before EVERY `GoatCoreClientProtocol` operation
/// so neither Pairing, Threads, Inbox, Bots, Thread Detail, nor Library can ever bypass incomplete
/// or failed Keychain cutover migration.
public final class CutoverGatedGoatCoreClient: GoatCoreClientProtocol, Sendable {
    let underlying: any GoatCoreClientProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any GoatCoreClientProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    /// Runs `body` on the wrapped client once the cutover gate allows `operation`, so a feature's own
    /// client protocol (for example the Threads tab's `ThreadListActionsClient`) forwards through the gate.
    public func gated<T: Sendable>(
        _ operation: String,
        _ body: @Sendable (any GoatCoreClientProtocol) async throws -> T
    ) async throws -> T {
        try await ensureCutoverAllowed(operation: operation)
        return try await body(underlying)
    }

    func ensureCutoverAllowed(operation: String) async throws {
        let (bootstrapState, uiState) = await cutoverGate.awaitMigration(waitForUnlock: false)
        guard bootstrapState.allowsClientStartup else {
            switch uiState {
            case .waitingForDeviceUnlock:
                throw GoatCoreError.rpcFailure(
                    message: "Unlock your iPhone to complete Keychain cutover before \(operation)."
                )
            case .postponed(let report):
                throw GoatCoreError.rpcFailure(message: report.summaryText)
            case .failed(let message):
                throw GoatCoreError.rpcFailure(message: message)
            default:
                throw GoatCoreError.rpcFailure(
                    message: "Keychain cutover migration must complete before \(operation)."
                )
            }
        }
    }

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "loading workspace")
        return try await underlying.loadWorkspaceSnapshot()
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "selecting machine")
        return try await underlying.selectMachine(id: id)
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        try await ensureCutoverAllowed(operation: "reconnecting machine")
        return try await underlying.reconnectMachine(id: id)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        try await ensureCutoverAllowed(operation: "removing machine")
        return try await underlying.removeMachine(id: id)
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await ensureCutoverAllowed(operation: "pairing machine")
        return try await underlying.pairMachine(input: input)
    }

    public func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "launching bot prompt")
        return try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID)
    }

    public func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        try await ensureCutoverAllowed(operation: "searching threads")
        return try await underlying.searchThreads(query: query)
    }

    public func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "updating pin state")
        return try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned)
    }

    public func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "updating archive state")
        return try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived)
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await ensureCutoverAllowed(operation: "resolving decision")
        try await underlying.resolveDecision(decisionID: decisionID, action: action)
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        try await ensureCutoverAllowed(operation: "answering decision")
        try await underlying.answerDecision(decisionID: decisionID, answer: answer)
    }

    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        try await ensureCutoverAllowed(operation: "answering decision")
        try await underlying.answerDecision(decisionID: decisionID, answers: answers)
    }

    public func dismissDecisionQuestion(decisionID: String) async throws {
        try await ensureCutoverAllowed(operation: "dismissing question")
        try await underlying.dismissDecisionQuestion(decisionID: decisionID)
    }

    public func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String {
        try await ensureCutoverAllowed(operation: "loading kept item")
        return try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID)
    }

    public func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try await ensureCutoverAllowed(operation: "loading workspace media")
        return try await underlying.loadWorkspaceMedia(threadID: threadID, path: path)
    }

    public var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    public var canLoadMemory: Bool { underlying.canLoadMemory }

    public func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        try await ensureCutoverAllowed(operation: "loading thread detail")
        return try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    public func sendMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?
    ) async throws -> ThreadMessageItem {
        try await ensureCutoverAllowed(operation: "sending message")
        return try await underlying.sendMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration
        )
    }

    public func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        try await ensureCutoverAllowed(operation: "stopping run")
        return try await underlying.stopThreadRun(threadID: threadID)
    }

    public func dispatchMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem],
        configuration: ComposerConfiguration?,
        dispatchMode: ComposerDispatchMode
    ) async throws -> ComposerDispatchResult {
        try await ensureCutoverAllowed(operation: "sending message")
        return try await underlying.dispatchMessage(
            threadID: threadID,
            text: text,
            attachments: attachments,
            configuration: configuration,
            dispatchMode: dispatchMode
        )
    }

    public func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot {
        try await ensureCutoverAllowed(operation: "resuming thread")
        return try await underlying.resumeThread(threadID: threadID)
    }

    public func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        try await ensureCutoverAllowed(operation: "starting a side chat")
        return try await underlying.startSideChat(threadID: threadID, prompt: prompt)
    }

    public func updateComposerConfiguration(
        threadID: String,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await ensureCutoverAllowed(operation: "updating composer settings")
        return try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration)
    }

    public func queueOutboxMessage(
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem]
    ) async throws -> OutboxMessageEntry {
        try await ensureCutoverAllowed(operation: "queueing message")
        return try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments)
    }

    public func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        try await ensureCutoverAllowed(operation: "retrying queued message")
        return try await underlying.retryOutboxMessage(entryID: entryID)
    }

    public func cancelOutboxMessage(entryID: String) async throws {
        try await ensureCutoverAllowed(operation: "cancelling queued message")
        try await underlying.cancelOutboxMessage(entryID: entryID)
    }

    public func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot {
        try await ensureCutoverAllowed(operation: "loading library settings")
        return try await underlying.loadLibrarySettings(identity: identity)
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode {
        try await ensureCutoverAllowed(operation: "updating notification privacy")
        return try await underlying.updateNotificationPrivacy(mode)
    }

    public func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference {
        try await ensureCutoverAllowed(operation: "updating appearance")
        return try await underlying.updateAppearancePreference(preference)
    }

    public func clearVolatileCache() async throws -> StorageCacheBreakdown {
        try await ensureCutoverAllowed(operation: "clearing volatile cache")
        return try await underlying.clearVolatileCache()
    }

    public func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot {
        try await ensureCutoverAllowed(operation: "loading diff snapshot")
        return try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope)
    }

    public func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail {
        try await ensureCutoverAllowed(operation: "loading file diff")
        return try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path)
    }

    public func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool {
        try await ensureCutoverAllowed(operation: "updating diff review state")
        return try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path)
    }

    public func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] {
        try await ensureCutoverAllowed(operation: "loading diff review comments")
        return try await underlying.loadDiffReviewComments(threadID: threadID, path: path)
    }

    public func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "browsing workspace files")
        return try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath)
    }

    public func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "expanding directory")
        return try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded)
    }

    public func loadFilePreview(
        threadID: String?,
        path: String,
        startLine: Int,
        endLine: Int
    ) async throws -> FilePreviewResult {
        try await ensureCutoverAllowed(operation: "previewing file")
        return try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine)
    }

    public func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await ensureCutoverAllowed(operation: "searching files")
        return try await underlying.searchFiles(threadID: threadID, query: query, limit: limit)
    }

    public func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "refreshing files")
        return try await underlying.invalidateFilePath(threadID: threadID, path: path)
    }

    public func createDirectory(scope: FilesScope, path: String) async throws {
        try await ensureCutoverAllowed(operation: "creating a directory")
        try await underlying.createDirectory(scope: scope, path: path)
    }

    public func loadFileContent(scope: FilesScope, path: String) async throws -> GoatFileContent {
        try await ensureCutoverAllowed(operation: "reading a file")
        return try await underlying.loadFileContent(scope: scope, path: path)
    }

    public func fileAssetURL(scope: FilesScope, path: String) async throws -> URL {
        try await ensureCutoverAllowed(operation: "loading a file asset")
        return try await underlying.fileAssetURL(scope: scope, path: path)
    }

    public func fileKind(scope: FilesScope, path: String) async throws -> FileEntryKind {
        try await ensureCutoverAllowed(operation: "checking a file")
        return try await underlying.fileKind(scope: scope, path: path)
    }

    public func canWriteFiles(scope: FilesScope) async throws -> Bool {
        try await ensureCutoverAllowed(operation: "checking file permissions")
        return try await underlying.canWriteFiles(scope: scope)
    }

    public func canReadFiles(scope: FilesScope) async throws -> Bool {
        try await ensureCutoverAllowed(operation: "checking file permissions")
        return try await underlying.canReadFiles(scope: scope)
    }

    public func loadFilesSnapshot(scope: FilesScope, dirPath: String) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "loading files")
        return try await underlying.loadFilesSnapshot(scope: scope, dirPath: dirPath)
    }

    public func setDirectoryExpanded(scope: FilesScope, dirPath: String, expanded: Bool) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "expanding a folder")
        return try await underlying.setDirectoryExpanded(scope: scope, dirPath: dirPath, expanded: expanded)
    }

    public func searchFiles(scope: FilesScope, query: String, limit: Int) async throws -> [FileSearchMatchItem] {
        try await ensureCutoverAllowed(operation: "searching files")
        return try await underlying.searchFiles(scope: scope, query: query, limit: limit)
    }

    public func invalidateFilePath(scope: FilesScope, path: String) async throws -> FilesSnapshot {
        try await ensureCutoverAllowed(operation: "refreshing files")
        return try await underlying.invalidateFilePath(scope: scope, path: path)
    }

    public func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "loading terminal sessions")
        return try await underlying.loadTerminalSnapshot(threadID: threadID)
    }

    public func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "selecting terminal session")
        return try await underlying.selectTerminalSession(sessionID: sessionID)
    }

    public func createTerminalSession(
        threadID: String?,
        cwd: String?,
        title: String?
    ) async throws -> TerminalSessionItem {
        try await ensureCutoverAllowed(operation: "creating terminal session")
        return try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title)
    }

    public func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem {
        try await ensureCutoverAllowed(operation: "sending terminal input")
        return try await underlying.sendTerminalInput(sessionID: sessionID, input: input)
    }

    public func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem {
        try await ensureCutoverAllowed(operation: "clearing terminal scrollback")
        return try await underlying.clearTerminalScrollback(sessionID: sessionID)
    }

    public func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
        try await ensureCutoverAllowed(operation: "reconnecting terminal session")
        return try await underlying.reconnectTerminalSession(sessionID: sessionID)
    }

    public func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "closing terminal session")
        return try await underlying.closeTerminalSession(sessionID: sessionID)
    }

    public func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        try await ensureCutoverAllowed(operation: "checking terminal access")
        return try await underlying.terminalAccess(environmentID: environmentID)
    }
    public func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        // Each roster is the whole turn, so only the newest one is kept for a slow reader (RN reads the current
        // projected turn, ThreadAgentsSheet.tsx:54-59).
        AsyncThrowingStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let task = Task {
                do {
                    try await ensureCutoverAllowed(operation: "subscribing to thread agents")
                    for try await roster in underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) {
                        continuation.yield(roster)
                    }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        try await ensureCutoverAllowed(operation: "stopping a thread agent")
        try await underlying.stopThreadAgent(environmentID: environmentID, target: target)
    }

    public func canStopThreadAgents(environmentID: String) async throws -> Bool {
        try await ensureCutoverAllowed(operation: "checking agent stop permission")
        return try await underlying.canStopThreadAgents(environmentID: environmentID)
    }

    public func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to terminal output")
        return try await underlying.subscribeTerminalOutput(sessionID: sessionID)
    }
    public func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "opening terminal")
        return try await underlying.openTerminal(threadID: threadID, terminalID: terminalID)
    }
    public func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem {
        try await ensureCutoverAllowed(operation: "resizing terminal")
        return try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows)
    }
    public func runTerminalProjectScript(threadID: String?, scriptID: String) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "running terminal project script")
        return try await underlying.runTerminalProjectScript(threadID: threadID, scriptID: scriptID)
    }

    public func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
        try await ensureCutoverAllowed(operation: "loading terminal launcher")
        return try await underlying.loadTerminalLauncherSnapshot()
    }

    public func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
        try await ensureCutoverAllowed(operation: "creating backing thread for terminal")
        return try await underlying.createTerminalBackingThread(request)
    }

    public func openTerminal(
        environmentID: String,
        threadID: String?,
        terminalID: String,
        cwd: String?,
        initialInput: String?
    ) async throws -> TerminalSnapshot {
        try await ensureCutoverAllowed(operation: "opening terminal")
        return try await underlying.openTerminal(
            environmentID: environmentID,
            threadID: threadID,
            terminalID: terminalID,
            cwd: cwd,
            initialInput: initialInput
        )
    }

    public func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot {
        try await ensureCutoverAllowed(operation: "loading pull requests")
        return try await underlying.loadPullRequests(filter: filter)
    }

    public func loadPullRequestDetail(prID: String) async throws -> PrDetailItem {
        try await ensureCutoverAllowed(operation: "loading pull request detail")
        return try await underlying.loadPullRequestDetail(prID: prID)
    }

    public func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem {
        try await ensureCutoverAllowed(operation: "updating pull request watch state")
        return try await underlying.setPullRequestWatched(prID: prID, watched: watched)
    }

    public func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem {
        try await ensureCutoverAllowed(operation: "performing pull request action")
        return try await underlying.performPullRequestAction(prID: prID, action: action)
    }

    // MARK: - Memory (Settings lane)
    public func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView {
        try await ensureCutoverAllowed(operation: "loading legacy Memory sharing")
        return try await underlying.loadLegacyMemoryHubSettings(environmentID: environmentID)
    }
    public func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult {
        try await ensureCutoverAllowed(operation: "updating legacy Memory sharing")
        return try await underlying.updateLegacyMemoryHubSettings(environmentID: environmentID, input: input)
    }

    public func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult {
        try await ensureCutoverAllowed(operation: "importing legacy memory")
        return try await underlying.importLegacyMemory(environmentID: environmentID, input: input)
    }

    public func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] {
        try await ensureCutoverAllowed(operation: "listing memory suggestions")
        return try await underlying.listLegacyMemorySuggestions(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }
    public func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult {
        try await ensureCutoverAllowed(operation: "accepting memory suggestion")
        return try await underlying.acceptLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }
    public func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws {
        try await ensureCutoverAllowed(operation: "dismissing memory suggestion")
        try await underlying.dismissLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }

    public func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to legacy conversation settings")
        return try await underlying.subscribeLegacyMemoryConversationSettings(environmentID: environmentID)
    }
    public func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {
        try await ensureCutoverAllowed(operation: "updating legacy conversation settings")
        try await underlying.updateLegacyMemoryConversationSettings(environmentID: environmentID, patch: patch)
    }

    public func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await ensureCutoverAllowed(operation: "loading memory owner policy")
        return try await underlying.loadLegacyMemoryOwnerPolicy(environmentID: environmentID)
    }
    public func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await ensureCutoverAllowed(operation: "updating memory owner policy")
        return try await underlying.updateLegacyMemoryOwnerPolicy(environmentID: environmentID, input: input)
    }


    public func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult {
        try await ensureCutoverAllowed(operation: "reverting legacy memory resolution")
        return try await underlying.revertLegacyMemoryResolution(environmentID: environmentID, input: input)
    }

    public func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to legacy memory access")
        return try await underlying.subscribeLegacyMemoryAccess(environmentID: environmentID)
    }

    public func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage {
        try await ensureCutoverAllowed(operation: "reading legacy memory source")
        return try await underlying.readLegacyMemorySource(environmentID: environmentID, input: input)
    }

    public func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage {
        try await ensureCutoverAllowed(operation: "loading legacy memory history")
        return try await underlying.loadLegacyMemoryHistory(environmentID: environmentID, input: input)
    }
    public func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus {
        try await ensureCutoverAllowed(operation: "loading legacy memory sync status")
        return try await underlying.loadLegacyMemorySyncStatus(environmentID: environmentID, input: input)
    }

    public func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to legacy memory changes")
        return try await underlying.subscribeLegacyMemoryChanges(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }
    public func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics {
        try await ensureCutoverAllowed(operation: "loading memory hub diagnostics")
        return try await underlying.loadLegacyMemoryHubDiagnostics(environmentID: environmentID)
    }
    public func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult {
        try await ensureCutoverAllowed(operation: "reconciling memory hub")
        return try await underlying.reconcileLegacyMemoryHub(environmentID: environmentID, input: input)
    }

    public func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await ensureCutoverAllowed(operation: "moving legacy memory")
        return try await underlying.moveLegacyMemory(environmentID: environmentID, request: request)
    }

    public func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage {
        try await ensureCutoverAllowed(operation: "searching legacy memory")
        return try await underlying.searchLegacyMemory(environmentID: environmentID, input: input)
    }

    public func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage {
        try await ensureCutoverAllowed(operation: "listing legacy memory")
        return try await underlying.listLegacyMemory(environmentID: environmentID, input: input)
    }

    public func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem {
        try await ensureCutoverAllowed(operation: "reading legacy memory")
        return try await underlying.readLegacyMemory(environmentID: environmentID, input: input)
    }

    public func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await ensureCutoverAllowed(operation: "editing legacy memory")
        return try await underlying.upsertLegacyMemory(environmentID: environmentID, input: input)
    }

    public func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await ensureCutoverAllowed(operation: "forgetting legacy memory")
        return try await underlying.forgetLegacyMemory(environmentID: environmentID, input: input)
    }

    public func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding {
        try await ensureCutoverAllowed(operation: "loading memory project binding")
        return try await underlying.loadLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }
    public func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        try await ensureCutoverAllowed(operation: "updating memory project binding")
        return try await underlying.updateLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }

    public func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult {
        try await ensureCutoverAllowed(operation: "resetting memory report attempts")
        return try await underlying.resetLegacyMemoryReportAttempts(environmentID: environmentID, input: input)
    }

    public func loadMemoryReachability() async throws -> [String: Bool] {
        try await ensureCutoverAllowed(operation: "loading memory reachability")
        return try await underlying.loadMemoryReachability()
    }

    public func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        try await ensureCutoverAllowed(operation: "loading host memory")
        return try await underlying.loadHostMemorySnapshot(environmentID: environmentID)
    }

    public func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        try await ensureCutoverAllowed(operation: "reading host memory")
        return try await underlying.readHostMemoryFile(environmentID: environmentID, path: path)
    }

    public func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to memory settings")
        return try await underlying.subscribeMemorySettings(environmentID: environmentID)
    }

    public func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        try await ensureCutoverAllowed(operation: "updating memory settings")
        try await underlying.updateMemorySettings(environmentID: environmentID, patch: patch)
    }

    public func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        try await ensureCutoverAllowed(operation: "loading memory dream providers")
        return try await underlying.loadMemoryDreamProviders(environmentID: environmentID)
    }

    public func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        try await ensureCutoverAllowed(operation: "reading memory file")
        return try await underlying.readMemoryFile(environmentID: environmentID, path: path, includeHistory: includeHistory)
    }

    public func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        try await ensureCutoverAllowed(operation: "listing memory history")
        return try await underlying.listMemoryHistoryRuns(environmentID: environmentID, limit: limit)
    }

    public func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        try await ensureCutoverAllowed(operation: "loading memory effective prompt")
        return try await underlying.loadMemoryEffectivePrompt(environmentID: environmentID)
    }

    public func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        try await ensureCutoverAllowed(operation: "writing memory file")
        return try await underlying.writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
    }

    public func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        try await ensureCutoverAllowed(operation: "removing memory file")
        return try await underlying.removeMemoryFile(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    public func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try await ensureCutoverAllowed(operation: "forgetting memory file")
        return try await underlying.forgetMemoryFile(environmentID: environmentID, path: path)
    }

    public func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        try await ensureCutoverAllowed(operation: "subscribing to memory status")
        return try await underlying.subscribeMemoryStatus(environmentID: environmentID)
    }

    public func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        try await ensureCutoverAllowed(operation: "listing memory files")
        return try await underlying.listMemoryFiles(environmentID: environmentID, includeConflicts: includeConflicts)
    }

    public func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try await ensureCutoverAllowed(operation: "searching memory")
        return try await underlying.searchMemory(environmentID: environmentID, query: query)
    }

    public func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        try await ensureCutoverAllowed(operation: "resetting bot memory")
        return try await underlying.resetBotMemory(environmentID: environmentID, botID: botID)
    }

    public func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        try await ensureCutoverAllowed(operation: "loading external memory sources")
        return try await underlying.loadMemoryExternalSources(environmentID: environmentID)
    }

    public func loadThreadReview(thread: GoatThreadRef) async throws -> ThreadReviewSnapshot {
        try await ensureCutoverAllowed(operation: "loading thread review")
        return try await underlying.loadThreadReview(thread: thread)
    }

    public func appendReviewCommentDraft(thread: GoatThreadRef, formattedComment: String) async throws {
        try await ensureCutoverAllowed(operation: "saving review comment")
        try await underlying.appendReviewCommentDraft(thread: thread, formattedComment: formattedComment)
    }

    public func appendReviewCommentDraft(
        thread: GoatThreadRef,
        formattedComment: String,
        attachments: [ThreadReviewCommentImageAttachment]
    ) async throws {
        try await ensureCutoverAllowed(operation: "saving review comment")
        try await underlying.appendReviewCommentDraft(
            thread: thread,
            formattedComment: formattedComment,
            attachments: attachments
        )
    }

    public func loadThreadGitStatus(thread: GoatThreadRef) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "loading git status")
        return try await underlying.loadThreadGitStatus(thread: thread)
    }

    public func loadThreadGitBranches(thread: GoatThreadRef, cursor: String?) async throws -> ThreadGitBranchPage {
        try await ensureCutoverAllowed(operation: "loading git branches")
        return try await underlying.loadThreadGitBranches(thread: thread, cursor: cursor)
    }

    public func runThreadGitAction(thread: GoatThreadRef, input: ThreadGitActionRequest) async throws -> ThreadGitActionOutcome {
        try await ensureCutoverAllowed(operation: "running git action")
        return try await underlying.runThreadGitAction(thread: thread, input: input)
    }

    public func runThreadGitAction(
        thread: GoatThreadRef,
        input: ThreadGitActionRequest,
        onProgress: (@MainActor @Sendable (ThreadGitActionProgressEvent) -> Void)?
    ) async throws -> ThreadGitActionOutcome {
        try await ensureCutoverAllowed(operation: "running git action")
        return try await underlying.runThreadGitAction(thread: thread, input: input, onProgress: onProgress)
    }

    public func pullThreadGitBranch(thread: GoatThreadRef) async throws -> ThreadGitActionOutcome {
        try await ensureCutoverAllowed(operation: "pulling latest branch")
        return try await underlying.pullThreadGitBranch(thread: thread)
    }

    public func createThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "creating branch")
        return try await underlying.createThreadGitBranch(thread: thread, branchName: branchName)
    }

    public func checkoutThreadGitBranch(thread: GoatThreadRef, branchName: String) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "checking out branch")
        return try await underlying.checkoutThreadGitBranch(thread: thread, branchName: branchName)
    }

    public func createThreadGitWorktree(thread: GoatThreadRef, input: ThreadGitCreateWorktreeInput) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "creating worktree")
        return try await underlying.createThreadGitWorktree(thread: thread, input: input)
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, reference: String) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "linking pull request")
        return try await underlying.linkThreadPullRequest(thread: thread, reference: reference)
    }

    public func unlinkThreadPullRequest(thread: GoatThreadRef, url: String) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "unlinking pull request")
        return try await underlying.unlinkThreadPullRequest(thread: thread, url: url)
    }

    public func setThreadPullRequestWatch(thread: GoatThreadRef, url: String, watching: Bool) async throws -> ThreadGitStatusSnapshot {
        try await ensureCutoverAllowed(operation: "updating pull request watch")
        return try await underlying.setThreadPullRequestWatch(thread: thread, url: url, watching: watching)
    }

    public func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot {
        try await ensureCutoverAllowed(operation: "loading thread header")
        return try await underlying.loadThreadChrome(threadID: threadID)
    }

    // MARK: - Media Studio

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "loading media capabilities")
        return try await underlying.fetchMediaCapabilities(environmentId: environmentId)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await ensureCutoverAllowed(operation: "loading media library")
        return try await underlying.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await ensureCutoverAllowed(operation: "updating media item")
        return try await underlying.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting media item")
        try await underlying.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await ensureCutoverAllowed(operation: "generating media")
        return try await underlying.generateMedia(environmentId: environmentId, request: request)
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await ensureCutoverAllowed(operation: "uploading media reference")
        return try await underlying.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "updating media provider")
        return try await underlying.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "saving media provider key")
        return try await underlying.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "removing media provider key")
        return try await underlying.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await ensureCutoverAllowed(operation: "loading media file")
        return try await underlying.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await ensureCutoverAllowed(operation: "downloading media file")
        return try await underlying.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
    // MARK: - ScheduledTasks (Settings lane)
    public func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        try await ensureCutoverAllowed(operation: "loading scheduled tasks")
        return try await underlying.loadScheduledTasks(environmentID: environmentID)
    }
    public func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        try await ensureCutoverAllowed(operation: "updating scheduled task")
        try await underlying.setScheduledTaskEnabled(environmentID: environmentID, taskID: taskID, enabled: enabled)
    }
    public func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        try await ensureCutoverAllowed(operation: "running scheduled task")
        try await underlying.runScheduledTaskNow(environmentID: environmentID, taskID: taskID)
    }

}
