import Foundation

// Preview only. The synthetic body comes from apps/mobile/src/testing/memoryNativeHarness.tsx:494-521;
// the USER.md shape comes from apps/mobile/src/features/settings/MemoryV2Screen.test.tsx:290-302.
enum PreviewMemoryFixture {
    static let path = "USER.md"
    static let content = "Synthetic memory body"
    static let revision = "00000000-0000-4000-8000-000000000004"
    static let updatedAt = "2026-10-15T00:00:00.000Z"

    static let file = GoatCoreMemoryFileEntry(
        path: path, kind: "l1", bytes: content.utf8.count, revision: revision,
        updatedAt: updatedAt, synced: true, virtualMerged: false, hasConflict: false,
        title: "User Profile"
    )

    static let document = GoatCoreMemoryFileDocument(
        path: path, kind: "l1", content: content, revision: revision, bytes: content.utf8.count,
        updatedAt: updatedAt, synced: true, virtualMerged: false, conflicts: []
    )
}

public extension PreviewGoatCoreClient {
    var canLoadMemory: Bool { true }
    /// Simulates a host forget acknowledgement in Preview only; the operation ID fences stale acknowledgements.
    func confirmPreviewLegacyMemoryForget(environmentID: String, memorySpaceID: String, memoryID: String, expectedOperationID: String) throws {
        try checkForcedError()
        try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemory.confirmForget(environmentID: environmentID, memorySpaceID: memorySpaceID, memoryID: memoryID, expectedOperationID: expectedOperationID)
        }
    }

    /// Simulates a host acknowledgement in Preview only; the revision fences newer writes.
    func confirmPreviewLegacyMemorySync(environmentID: String, memorySpaceID: String, memoryID: String, expectedRevision: String) throws {
        try checkForcedError()
        try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemory.confirmSync(environmentID: environmentID, memorySpaceID: memorySpaceID, memoryID: memoryID, expectedRevision: expectedRevision)
        }
    }

    /// Simulates a remote configuration change in Preview only.
    func setPreviewLegacyMemoryConfiguredModel(environmentID: String, selection: GoatCoreLegacyMemoryModelSelection?) throws {
        try legacyMemoryConversation.setConfiguredModel(environmentID: environmentID, selection: selection)
    }

    func loadLegacyMemoryHubSettings(environmentID: String) async throws -> GoatCoreLegacyMemoryHubSettingsView {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            try legacyMemoryHub.get(environmentID: environmentID)
        }
    }
    func updateLegacyMemoryHubSettings(environmentID: String, input: GoatCoreLegacyMemoryHubUpdateInput) async throws -> GoatCoreLegacyMemoryHubUpdateResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            try legacyMemoryHub.update(environmentID: environmentID, input: input)
        }
    }

    func importLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryImportInput) async throws -> GoatCoreLegacyMemoryImportResult {
        try checkForcedError()
        let operation: GoatCoreLegacyMemoryOperation
        switch input {
        case .baseline, .compare: operation = .compareImports
        case .discover, .preview, .apply, .status: operation = .importProvider
        }
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: operation) {
            try legacyMemoryImport.perform(environmentID: environmentID, input: input, memory: legacyMemory, projects: legacyMemoryProjects, hub: legacyMemoryHub)
        }
    }

    func listLegacyMemorySuggestions(environmentID: String, memorySpaceID: String) async throws -> [GoatCoreLegacyMemorySuggestion] {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemorySuggestions.list(environmentID: environmentID, spaceID: memorySpaceID)
        }
    }
    func acceptLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws -> GoatCoreLegacyMemorySuggestionAcceptResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .mutateSuggestions) {
            try legacyMemorySuggestions.accept(environmentID: environmentID, spaceID: memorySpaceID, suggestionID: suggestionID)
        }
    }
    func dismissLegacyMemorySuggestion(environmentID: String, memorySpaceID: String, suggestionID: String) async throws {
        try checkForcedError()
        try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .mutateSuggestions) {
            try legacyMemorySuggestions.dismiss(environmentID: environmentID, spaceID: memorySpaceID, suggestionID: suggestionID)
        }
    }

    func subscribeLegacyMemoryConversationSettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryConversationSettings, any Error> {
        try checkForcedError()
        return try legacyMemoryAccess.withVisibleMemory(environmentID: environmentID) {
            try legacyMemoryConversation.subscribe(environmentID: environmentID)
        }
    }
    func updateLegacyMemoryConversationSettings(environmentID: String, patch: GoatCoreLegacyMemoryConversationPatch) async throws {
        try checkForcedError()
        try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            try legacyMemoryConversation.update(environmentID: environmentID, patch: patch)
        }
    }

    func loadLegacyMemoryOwnerPolicy(environmentID: String) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            try legacyMemoryOwner.get(environmentID: environmentID)
        }
    }
    func updateLegacyMemoryOwnerPolicy(environmentID: String, input: GoatCoreLegacyMemoryOwnerPolicyUpdateInput) async throws -> GoatCoreLegacyMemoryOwnerPolicyView {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            try legacyMemoryOwner.update(environmentID: environmentID, input: input)
        }
    }

    func revertLegacyMemoryResolution(environmentID: String, input: GoatCoreLegacyMemoryRevertInput) async throws -> GoatCoreLegacyMemoryRevertResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .revert) {
            try legacyMemory.revert(environmentID: environmentID, input: input)
        }
    }
    func subscribeLegacyMemoryAccess(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryAccessSnapshot, any Error> {
        try checkForcedError()
        return try legacyMemoryAccess.subscribe(environmentID: environmentID)
    }

    /// Changes only the synthetic Preview session; production grants come from the host.
    func setPreviewLegacyMemoryAccess(environmentID: String, snapshot: GoatCoreLegacyMemoryAccessSnapshot) throws {
        try legacyMemoryAccess.set(environmentID: environmentID, snapshot: snapshot)
        if environmentID == "synthetic-selected-tunnel" {
            if !snapshot.allows(.read) { legacyMemory.finishChangeSubscriptions() }
            if !snapshot.allows(.importProvider) { legacyMemoryImport.invalidateSession() }
            if !snapshot.allows(.read) && !snapshot.allows(.write) && !snapshot.allows(.administer) { legacyMemoryConversation.finish() }
        }
    }
    func readLegacyMemorySource(environmentID: String, input: GoatCoreLegacyMemoryReadSourceInput) async throws -> GoatCoreLegacyMemorySourcePage {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .readSource) {
            try legacyMemory.readSource(environmentID: environmentID, input: input)
        }
    }
    func loadLegacyMemoryHistory(environmentID: String, input: GoatCoreLegacyMemoryHistoryInput) async throws -> GoatCoreLegacyMemoryHistoryPage {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemory.history(environmentID: environmentID, input: input)
        }
    }
    func loadLegacyMemorySyncStatus(environmentID: String, input: GoatCoreLegacyMemorySyncStatusInput) async throws -> GoatCoreLegacyMemorySyncStatus {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            let selected = environmentID == "synthetic-selected-tunnel"
            let pending: Int
            if selected { pending = try legacyMemory.pendingCount(environmentID: environmentID) } else { pending = 0 }
            let status = try legacyMemoryHub.memoryStatus(environmentID: environmentID)
            let coverage: GoatCoreLegacyMemoryIndexCoverage?
            if selected { coverage = try legacyMemory.indexCoverage(environmentID: environmentID) } else { coverage = nil }
            return try PreviewLegacyMemoryStatusFixture.make(pendingSync: pending,
                includeRetainedLocalSpaceId: input.includeRetainedLocalSpaceId, state: status.state,
                memorySpaceID: status.space, retainedLocalSpaceID: status.retained, indexCoverage: coverage)
        }
    }
    func subscribeLegacyMemoryChanges(environmentID: String, memorySpaceID: String) async throws -> AsyncThrowingStream<GoatCoreLegacyMemoryChangeSignal, any Error> {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemory.subscribe(environmentID: environmentID, memorySpaceID: memorySpaceID)
        }
    }

    // apps/mobile/src/features/settings/MemorySyncDiagnostics.test.tsx:37-55; rearming does not establish sync.
    func loadLegacyMemoryHubDiagnostics(environmentID: String) async throws -> GoatCoreLegacyMemoryHubDiagnostics {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            GoatCoreLegacyMemoryHubDiagnostics(version: 7, publication: .init(state: "last_valid"), readiness: "ready", connection: "unreachable",
                recoverableHolds: ["availability"], permanentHolds: [], reconcile: "available")
        }
    }

    func reconcileLegacyMemoryHub(environmentID: String, input: GoatCoreLegacyMemoryHubReconcileInput) async throws -> GoatCoreLegacyMemoryHubReconcileResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            guard input.environmentId == environmentID, input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.expectedVersion == 7 else { throw GoatCoreError.rpcFailure(message: "Preview memory diagnostics changed") }
            return GoatCoreLegacyMemoryHubReconcileResult(version: 7, rearmedClasses: ["availability"])
        }
    }
    func moveLegacyMemory(environmentID: String, request: GoatCoreLegacyMemoryMoveRequest) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemory.move(environmentID: environmentID, request: request)
        }
    }
    func searchLegacyMemory(environmentID: String, input: GoatCoreLegacyMemorySearchInput) async throws -> GoatCoreLegacyMemoryPage {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemory.search(environmentID: environmentID, input: input)
        }
    }
    func listLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryListInput) async throws -> GoatCoreLegacyMemoryPage {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemory.list(environmentID: environmentID, input: input)
        }
    }
    func readLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryReadInput) async throws -> GoatCoreLegacyMemoryItem {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .read) {
            try legacyMemory.read(environmentID: environmentID, input: input)
        }
    }
    func upsertLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryUpsertInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemory.upsert(environmentID: environmentID, input: input)
        }
    }
    func forgetLegacyMemory(environmentID: String, input: GoatCoreLegacyMemoryForgetInput) async throws -> GoatCoreLegacyMemoryMutationReceipt {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            let result = try legacyMemory.forget(environmentID: environmentID, input: input)
            legacyMemoryImport.noteForgotten(memoryID: input.memoryId)
            legacyMemorySuggestions.discardIfMatching(memoryID: input.memoryId)
            return result
        }
    }
    func loadLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingGetInput) async throws -> GoatCoreLegacyMemoryProjectBinding {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemoryProjects.get(environmentID: environmentID, input: input)
        }
    }
    func updateLegacyMemoryProjectBinding(environmentID: String, input: GoatCoreLegacyMemoryProjectBindingUpdateInput) async throws -> GoatCoreLegacyMemoryProjectBindingUpdateResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .write) {
            try legacyMemoryProjects.update(environmentID: environmentID, input: input)
        }
    }
    // apps/mobile/src/features/settings/SettingsMemoryRouteScreen.test.tsx:1591-1630: one report remains unchanged.
    func resetLegacyMemoryReportAttempts(environmentID: String, input: GoatCoreLegacyMemoryReportResetInput) async throws -> GoatCoreLegacyMemoryReportResetResult {
        try checkForcedError()
        return try legacyMemoryAccess.withAuthorization(environmentID: environmentID, operation: .administer) {
            guard input.environmentId == environmentID, input.memorySpaceId == "00000000-0000-4000-8000-000000000001",
                  input.reportIds == [String(repeating: "a", count: 64)] else {
                throw GoatCoreError.rpcFailure(message: "Unknown Preview memory report")
            }
            return GoatCoreLegacyMemoryReportResetResult(resetCount: 0, unchangedCount: 1)
        }
    }
    func subscribeMemorySettings(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemorySettingsState, any Error> {
        try checkForcedError()
        return memorySettings.subscribe(environmentID: environmentID)
    }

    /// Changes only the synthetic Preview settings access state.
    func setPreviewMemorySettingsAccess(environmentID: String, state: String) throws {
        try memorySettings.setAccess(environmentID: environmentID, state: state)
    }

    func updateMemorySettings(environmentID: String, patch: GoatCoreMemorySettingsPatch) async throws {
        try checkForcedError()
        try memorySettings.update(environmentID: environmentID, patch: patch)
    }

    // GOAT 2 snapshot inputs: apps/mobile/src/features/settings/Goat2Memory.test.ts:12-65.
    func subscribeMemoryStatus(environmentID: String) async throws -> AsyncThrowingStream<GoatCoreMemoryLiveStatus, any Error> {
        try checkForcedError()
        return memorySettings.subscribeStatus(environmentID: environmentID)
    }

    func loadMemoryDreamProviders(environmentID: String) async throws -> [GoatCoreMemoryDreamProvider] {
        try checkForcedError()
        // apps/mobile/src/features/settings/SettingsMemoryRouteScreen.memorySettings.test.tsx:84-87.
        return [.init(instanceId: "codex", name: "Codex", canAuthorize: true),
                .init(instanceId: "claudeAgent", name: "Claude", canAuthorize: true),
                .init(instanceId: "cursor", name: "Cursor", canAuthorize: false)]
    }

    func listMemoryHistoryRuns(environmentID: String, limit: Int) async throws -> [GoatCoreMemoryHistoryRun] {
        try checkForcedError()
        guard limit > 0, !memoryFiles.wasForgotten(environmentID: environmentID, path: "USER.md") else { return [] }
        let file = GoatCoreMemoryHistoryRunFile(pageId: "USER.md", path: "USER.md", beforeRevision: nil,
            afterRevision: nil, unifiedDiff: "+Synthetic memory body", factsAdded: 1, factsMovedToHistory: 0, factsRemoved: 0)
        return [GoatCoreMemoryHistoryRun(runId: "run-1", kind: "edit", at: "2026-12-02T00:00:00Z",
            actor: "ui", deviceId: "device-1", summary: "Edited USER.md", revertible: true, revertedBy: nil, files: [file])]
    }

    func loadMemoryEffectivePrompt(environmentID: String) async throws -> GoatCoreMemoryEffectivePrompt {
        try checkForcedError()
        guard let document = memoryFiles.current(environmentID: environmentID, path: "USER.md") else {
            return GoatCoreMemoryEffectivePrompt(botId: nil, excludeSharedMemory: false, l1Hash: "hash", slots: [], rendered: "")
        }
        let text = document.content
        let slot = GoatCoreMemoryPromptSlot(slot: "User Profile", path: "USER.md", charsUsed: text.count,
            charsBudget: 2000, truncatedChars: 0, included: true, reason: nil)
        return GoatCoreMemoryEffectivePrompt(botId: nil, excludeSharedMemory: false, l1Hash: "hash", slots: [slot], rendered: text)
    }

    func loadMemoryExternalSources(environmentID: String) async throws -> GoatCoreMemoryExternalSources {
        try checkForcedError()
        return GoatCoreMemoryExternalSources(sources: [], supported: true)
    }
    // The legacy harness environments and the Preview workspace's GOAT 2 hosts use separate fixture IDs.
    func loadMemoryReachability() async throws -> [String: Bool] {
        try checkForcedError()
        return ["synthetic-selected-tunnel": true, "synthetic-device": true,
                "mac-studio": true, "macbookpro2": true]
    }
    func loadHostMemorySnapshot(environmentID: String) async throws -> GoatCoreMemorySnapshot {
        try checkForcedError()
        return GoatCoreMemorySnapshot(status: nil, files: memoryFiles.list(environmentID: environmentID), available: true)
    }

    func readHostMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryFileDocument {
        try checkForcedError()
        return try memoryFiles.read(environmentID: environmentID, path: path, includeHistory: false)
    }

    func listMemoryFiles(environmentID: String, includeConflicts: Bool) async throws -> [GoatCoreMemoryFileEntry] {
        try checkForcedError()
        return memoryFiles.list(environmentID: environmentID)
    }

    func readMemoryFile(environmentID: String, path: String, includeHistory: Bool) async throws -> GoatCoreMemoryFileDocument {
        try checkForcedError()
        return try memoryFiles.read(environmentID: environmentID, path: path, includeHistory: includeHistory)
    }

    func removeMemoryFile(environmentID: String, path: String, baseRevision: String) async throws -> GoatCoreMemoryRemoveResult {
        try checkForcedError()
        let result = try memoryFiles.remove(environmentID: environmentID, path: path, baseRevision: baseRevision)
        memorySettings.notifyFileChange(environmentID: environmentID)
        return result
    }

    func writeMemoryFile(environmentID: String, path: String, content: String, baseRevision: String) async throws -> GoatCoreMemoryEditResult {
        try checkForcedError()
        let result = try memoryFiles.write(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
        memorySettings.notifyFileChange(environmentID: environmentID)
        return result
    }

    func searchMemory(environmentID: String, query: String) async throws -> GoatCoreMemoryFullSearchResult {
        try checkForcedError()
        return memoryFiles.search(environmentID: environmentID, query: query)
    }

    func forgetMemoryFile(environmentID: String, path: String) async throws -> GoatCoreMemoryForgetResult {
        try checkForcedError()
        let result = memoryFiles.forget(environmentID: environmentID, path: path)
        memorySettings.notifyFileChange(environmentID: environmentID, newTombstone: !result.noop)
        return result
    }

    func resetBotMemory(environmentID: String, botID: String) async throws -> GoatCoreMemoryBotResetResult {
        try checkForcedError()
        let result = try memoryFiles.resetBot(environmentID: environmentID, botID: botID)
        memorySettings.notifyFileChange(environmentID: environmentID)
        return result
    }
}
