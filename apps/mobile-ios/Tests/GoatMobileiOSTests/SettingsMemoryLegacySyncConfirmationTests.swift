import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory Preview sync confirmation")
struct SettingsMemoryLegacySyncConfirmationTests {
    @Test func acknowledgedMemoryCanMoveWithoutPretendingPendingWorkIsSynced() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let memory = "00000000-0000-4000-8000-000000000092"
        let created = try await client.upsertLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000093", memoryId: memory, expectedHeads: [], scope: .user,
            assertionKind: "fact", payload: .init(text: "Synthetic synced memory", evidence: [.init(origin: "user", messageIds: [])],
                derivedFromMemoryRevisions: []), baseBoundary: nil))
        #expect(created.pendingSync)
        let revision = try #require(created.revisionId)
        let move = GoatCoreLegacyMemoryMoveInput(memorySpaceId: space, memoryId: memory,
            operationId: "00000000-0000-4000-8000-000000000094", expectedHeads: [revision], expectedScopeVersion: 0,
            fromScope: .user, toScope: .project(projectKey: .explicit(sharedProjectId: "synthetic-project")))
        do {
            _ = try await client.moveLegacyMemory(environmentID: environment, request: .move(move))
            Issue.record("Pending memory must not move")
        } catch { }
        do {
            try client.confirmPreviewLegacyMemorySync(environmentID: environment, memorySpaceID: space, memoryID: memory,
                expectedRevision: "00000000-0000-4000-8000-000000000099")
            Issue.record("A stale confirmation must fail")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .revisionChanged) }
        try client.confirmPreviewLegacyMemorySync(environmentID: environment, memorySpaceID: space, memoryID: memory, expectedRevision: revision)
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init())
        #expect(status.pendingSync == 0)
        let result = try await client.moveLegacyMemory(environmentID: environment, request: .move(move))
        #expect(result.outcome == "accepted")
    }
    @Test func acknowledgedForgetClearsPendingWithoutRestoringContent() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let memory = "00000000-0000-4000-8000-000000000002"
        let operation = "00000000-0000-4000-8000-000000000095"
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: operation, memoryId: memory, expectedHeads: ["00000000-0000-4000-8000-000000000004"]))
        do {
            try client.confirmPreviewLegacyMemoryForget(environmentID: environment, memorySpaceID: space, memoryID: memory,
                expectedOperationID: "00000000-0000-4000-8000-000000000096")
            Issue.record("A stale forget confirmation must fail")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .revisionChanged) }
        try client.confirmPreviewLegacyMemoryForget(environmentID: environment, memorySpaceID: space, memoryID: memory, expectedOperationID: operation)
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init())
        let forgotten = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memory))
        #expect(status.pendingSync == 0 && forgotten.pendingSync == false && forgotten.payload == nil)
    }

}
