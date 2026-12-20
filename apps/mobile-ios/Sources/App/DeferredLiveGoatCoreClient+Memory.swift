import Foundation

extension DeferredLiveGoatCoreClient {
    var canLoadMemory: Bool { resolvedClientIfReady()?.canLoadMemory ?? false }

    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        try await resolveForPenPairing().loadHostMemorySnapshot(environmentID: environmentID)
    }

    func loadMemoryReachability() async throws -> [String: Bool] {
        try await resolveForPenPairing().loadMemoryReachability()
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        try await resolveForPenPairing().readHostMemoryFile(environmentID: environmentID, path: path)
    }

    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        try await resolveForPenPairing().subscribeMemorySettings(environmentID: environmentID)
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        try await resolveForPenPairing().updateMemorySettings(environmentID: environmentID, patch: patch)
    }

    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        try await resolveForPenPairing().loadMemoryDreamProviders(environmentID: environmentID)
    }

    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        try await resolveForPenPairing().readMemoryFile(environmentID: environmentID, path: path, includeHistory: includeHistory)
    }

    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        try await resolveForPenPairing().listMemoryHistoryRuns(environmentID: environmentID, limit: limit)
    }

    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        try await resolveForPenPairing().loadMemoryEffectivePrompt(environmentID: environmentID)
    }

    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        try await resolveForPenPairing().writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
    }

    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        try await resolveForPenPairing().removeMemoryFile(environmentID: environmentID, path: path, baseRevision: baseRevision)
    }

    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try await resolveForPenPairing().forgetMemoryFile(environmentID: environmentID, path: path)
    }

    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        try await resolveForPenPairing().subscribeMemoryStatus(environmentID: environmentID)
    }

    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        try await resolveForPenPairing().listMemoryFiles(environmentID: environmentID, includeConflicts: includeConflicts)
    }

    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try await resolveForPenPairing().searchMemory(environmentID: environmentID, query: query)
    }

    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        try await resolveForPenPairing().resetBotMemory(environmentID: environmentID, botID: botID)
    }

    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        try await resolveForPenPairing().loadMemoryExternalSources(environmentID: environmentID)
    }

    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        try await resolveForPenPairing().subscribeLegacyMemoryAccess(environmentID: environmentID)
    }

    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView {
        try await resolveForPenPairing().loadLegacyMemoryHubSettings(environmentID: environmentID)
    }

    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult {
        try await resolveForPenPairing().updateLegacyMemoryHubSettings(environmentID: environmentID, input: input)
    }

    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult {
        try await resolveForPenPairing().importLegacyMemory(environmentID: environmentID, input: input)
    }

    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] {
        try await resolveForPenPairing().listLegacyMemorySuggestions(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }

    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult {
        try await resolveForPenPairing().acceptLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }

    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws {
        try await resolveForPenPairing().dismissLegacyMemorySuggestion(environmentID: environmentID, memorySpaceID: memorySpaceID, suggestionID: suggestionID)
    }

    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        try await resolveForPenPairing().subscribeLegacyMemoryConversationSettings(environmentID: environmentID)
    }

    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {
        try await resolveForPenPairing().updateLegacyMemoryConversationSettings(environmentID: environmentID, patch: patch)
    }

    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await resolveForPenPairing().loadLegacyMemoryOwnerPolicy(environmentID: environmentID)
    }

    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try await resolveForPenPairing().updateLegacyMemoryOwnerPolicy(environmentID: environmentID, input: input)
    }

    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult {
        try await resolveForPenPairing().revertLegacyMemoryResolution(environmentID: environmentID, input: input)
    }

    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage {
        try await resolveForPenPairing().readLegacyMemorySource(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage {
        try await resolveForPenPairing().loadLegacyMemoryHistory(environmentID: environmentID, input: input)
    }

    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus {
        try await resolveForPenPairing().loadLegacyMemorySyncStatus(environmentID: environmentID, input: input)
    }

    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        try await resolveForPenPairing().subscribeLegacyMemoryChanges(environmentID: environmentID, memorySpaceID: memorySpaceID)
    }

    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics {
        try await resolveForPenPairing().loadLegacyMemoryHubDiagnostics(environmentID: environmentID)
    }

    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult {
        try await resolveForPenPairing().reconcileLegacyMemoryHub(environmentID: environmentID, input: input)
    }

    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await resolveForPenPairing().moveLegacyMemory(environmentID: environmentID, request: request)
    }

    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage {
        try await resolveForPenPairing().searchLegacyMemory(environmentID: environmentID, input: input)
    }

    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage {
        try await resolveForPenPairing().listLegacyMemory(environmentID: environmentID, input: input)
    }

    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem {
        try await resolveForPenPairing().readLegacyMemory(environmentID: environmentID, input: input)
    }

    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await resolveForPenPairing().upsertLegacyMemory(environmentID: environmentID, input: input)
    }

    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try await resolveForPenPairing().forgetLegacyMemory(environmentID: environmentID, input: input)
    }

    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding {
        try await resolveForPenPairing().loadLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }

    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        try await resolveForPenPairing().updateLegacyMemoryProjectBinding(environmentID: environmentID, input: input)
    }

    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult {
        try await resolveForPenPairing().resetLegacyMemoryReportAttempts(environmentID: environmentID, input: input)
    }
}
