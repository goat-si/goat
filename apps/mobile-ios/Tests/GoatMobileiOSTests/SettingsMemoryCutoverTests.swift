import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory cutover")
struct SettingsMemoryCutoverTests {
    @Test func everyMemoryOperationIsBlockedWhileProtectedDataIsLocked() async {
        let provider = FakeProtectedDataProvider(available: false)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(), protectedDataGate: protectedData
        )
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(
            reader: reader, protectedDataGate: protectedData
        ))
        let client = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        let operations: [@Sendable () async throws -> Void] = [
            { _ = try await client.revertLegacyMemoryResolution(environmentID: "e", input: .init(memorySpaceId: "s", operationId: "o", memoryId: "m", resolutionId: "r", restoredRevisionId: "v", expectedHeads: ["h"])) },
            { _ = try await client.subscribeLegacyMemoryAccess(environmentID: "e") },
            { _ = try await client.readLegacyMemorySource(environmentID: "e", input: .init(memorySpaceId: "s", memoryId: "m", limit: 20, sourceThread: .init(environmentId: "e", threadId: "t"), messageIds: ["x"])) },
            { _ = try await client.loadLegacyMemoryHistory(environmentID: "e", input: .init(memorySpaceId: "s", memoryId: "m", limit: 20)) },
            { _ = try await client.loadLegacyMemorySyncStatus(environmentID: "e", input: .init()) },
            { _ = try await client.subscribeLegacyMemoryChanges(environmentID: "e", memorySpaceID: "s") },
            { _ = try await client.loadLegacyMemoryHubDiagnostics(environmentID: "e") },
            { _ = try await client.reconcileLegacyMemoryHub(environmentID: "e", input: .init(memorySpaceId: "s", environmentId: "e", expectedVersion: 7)) },
            { _ = try await client.moveLegacyMemory(environmentID: "e", request: .move(.init(memorySpaceId: "s", memoryId: "m", operationId: "o", expectedHeads: [], expectedScopeVersion: 0, fromScope: .user, toScope: .user))) },
            { _ = try await client.searchLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", limit: 20, query: "x")) },
            { _ = try await client.listLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", limit: 20, includeQuarantined: true)) },
            { _ = try await client.readLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", memoryId: "m")) },
            { _ = try await client.upsertLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", operationId: "o", memoryId: "m", expectedHeads: [], scope: .user, assertionKind: "fact", payload: .init(text: "x", evidence: [], derivedFromMemoryRevisions: []), baseBoundary: nil)) },
            { _ = try await client.forgetLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", operationId: "o", memoryId: "m", expectedHeads: [])) },
            { _ = try await client.loadLegacyMemoryProjectBinding(environmentID: "e", input: .init(memorySpaceId: "s", project: .init(environmentId: "e", projectId: "p"))) },
            { _ = try await client.updateLegacyMemoryProjectBinding(environmentID: "e", input: .init(memorySpaceId: "s", project: .init(environmentId: "e", projectId: "p"), requestId: "r", expectedVersion: 1, action: .useRepository)) },
            { _ = try await client.resetLegacyMemoryReportAttempts(environmentID: "e", input: .init(memorySpaceId: "s", environmentId: "e", reportIds: ["r"])) },
            { _ = try await client.loadMemoryReachability() },
            { _ = try await client.loadHostMemorySnapshot(environmentID: "e") },
            { _ = try await client.readHostMemoryFile(environmentID: "e", path: "USER.md") },
            { _ = try await client.subscribeMemorySettings(environmentID: "e") },
            { try await client.updateMemorySettings(environmentID: "e", patch: .init(memoryEnabled: false)) },
            { _ = try await client.loadMemoryDreamProviders(environmentID: "e") },
            { _ = try await client.subscribeMemoryStatus(environmentID: "e") },
            { _ = try await client.listMemoryFiles(environmentID: "e", includeConflicts: true) },
            { _ = try await client.readMemoryFile(environmentID: "e", path: "USER.md", includeHistory: true) },
            { _ = try await client.listMemoryHistoryRuns(environmentID: "e", limit: 100) },
            { _ = try await client.loadMemoryEffectivePrompt(environmentID: "e") },
            { _ = try await client.writeMemoryFile(environmentID: "e", path: "USER.md", content: "x", baseRevision: "r") },
            { _ = try await client.removeMemoryFile(environmentID: "e", path: "USER.md", baseRevision: "r") },
            { _ = try await client.forgetMemoryFile(environmentID: "e", path: "USER.md") },
            { _ = try await client.searchMemory(environmentID: "e", query: "x") },
            { _ = try await client.resetBotMemory(environmentID: "e", botID: "bot") },
            { _ = try await client.loadMemoryExternalSources(environmentID: "e") }
        ]
        for (index, operation) in operations.enumerated() {
            do {
                try await operation()
                Issue.record("Operation \(index) bypassed locked cutover")
            } catch let error as GoatCoreError {
                guard case .rpcFailure(let message) = error else {
                    Issue.record("Operation \(index) did not return the cutover error")
                    continue
                }
                #expect(message.contains("Unlock your iPhone"))
            } catch {
                Issue.record("Operation \(index) returned an unexpected error")
            }
        }
    }
}
