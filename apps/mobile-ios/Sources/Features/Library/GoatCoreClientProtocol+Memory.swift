import Foundation

public extension GoatCoreClientProtocol {
    var canLoadMemory: Bool { false }
    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemoryHubSettings")
    }
    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateLegacyMemoryHubSettings")
    }

    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "importLegacyMemory")
    }

    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] { throw GoatCoreError.coreBindingNotAttached(operation: "listLegacyMemorySuggestions") }
    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult { throw GoatCoreError.coreBindingNotAttached(operation: "acceptLegacyMemorySuggestion") }
    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws { throw GoatCoreError.coreBindingNotAttached(operation: "dismissLegacyMemorySuggestion") }

    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeLegacyMemoryConversationSettings")
    }
    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateLegacyMemoryConversationSettings")
    }

    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemoryOwnerPolicy")
    }
    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateLegacyMemoryOwnerPolicy")
    }

    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "revertLegacyMemoryResolution")
    }
    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeLegacyMemoryAccess")
    }
    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage {
        throw GoatCoreError.coreBindingNotAttached(operation: "readLegacyMemorySource")
    }
    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemoryHistory")
    }
    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemorySyncStatus")
    }
    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeLegacyMemoryChanges")
    }
    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemoryHubDiagnostics")
    }
    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "reconcileLegacyMemoryHub")
    }
    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        throw GoatCoreError.coreBindingNotAttached(operation: "moveLegacyMemory")
    }
    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchLegacyMemory")
    }
    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage {
        throw GoatCoreError.coreBindingNotAttached(operation: "listLegacyMemory")
    }
    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "readLegacyMemory")
    }
    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        throw GoatCoreError.coreBindingNotAttached(operation: "upsertLegacyMemory")
    }
    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        throw GoatCoreError.coreBindingNotAttached(operation: "forgetLegacyMemory")
    }
    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadLegacyMemoryProjectBinding")
    }
    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateLegacyMemoryProjectBinding")
    }
    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "resetLegacyMemoryReportAttempts")
    }
    func loadMemoryReachability() async throws -> [String: Bool] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryReachability")
    }
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadHostMemorySnapshot")
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "readHostMemoryFile")
    }

    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeMemorySettings")
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateMemorySettings")
    }

    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryDreamProviders")
    }

    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        throw GoatCoreError.coreBindingNotAttached(operation: "readMemoryFile")
    }

    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        throw GoatCoreError.coreBindingNotAttached(operation: "listMemoryHistoryRuns")
    }

    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryEffectivePrompt")
    }

    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "writeMemoryFile")
    }

    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "removeMemoryFile")
    }

    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "forgetMemoryFile")
    }

    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        throw GoatCoreError.coreBindingNotAttached(operation: "subscribeMemoryStatus")
    }

    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        throw GoatCoreError.coreBindingNotAttached(operation: "listMemoryFiles")
    }

    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "searchMemory")
    }

    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "resetBotMemory")
    }

    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryExternalSources")
    }
}
