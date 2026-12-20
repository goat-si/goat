import Foundation

/// Settings > Memory, gated in #6766's pattern: the capability reads false until the keychain cutover completes, and
/// every call waits for the cutover before it touches the underlying client.
extension CutoverGatedGoatCoreClient {
    // MARK: - Memory (Settings lane)
    public var canLoadMemory: Bool {
        cutoverGate.allowsClientStartupSync ? underlying.canLoadMemory : false
    }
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
}
