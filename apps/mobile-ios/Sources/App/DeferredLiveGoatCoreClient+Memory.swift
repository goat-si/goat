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
}
