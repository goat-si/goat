import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy Preview collection")
struct SettingsMemoryLegacyCollectionTests {
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private func create(memoryID: String, operationID: String) -> GoatCoreLegacyMemoryUpsertInput {
        .init(memorySpaceId: space, operationId: operationID, memoryId: memoryID, expectedHeads: [], scope: .user,
            assertionKind: "fact", payload: .init(text: "Synthetic collection record", evidence: [.init(origin: "user", messageIds: [])],
                derivedFromMemoryRevisions: []), baseBoundary: nil)
    }
    @Test func operationIDsAreFencedAcrossRecords() async throws {
        let client = PreviewGoatCoreClient()
        let operation = "00000000-0000-4000-8000-000000000050"
        let first = create(memoryID: "00000000-0000-4000-8000-000000000051", operationID: operation)
        let second = create(memoryID: "00000000-0000-4000-8000-000000000052", operationID: operation)
        _ = try await client.upsertLegacyMemory(environmentID: environment, input: first)
        do {
            _ = try await client.upsertLegacyMemory(environmentID: environment, input: second)
            Issue.record("A request ID cannot be reused for another memory")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .operationIdReused) }
    }
    @Test func paginationCursorExpiresWhenCollectionChanges() async throws {
        let client = PreviewGoatCoreClient()
        let memory = "00000000-0000-4000-8000-000000000051"
        let created = try await client.upsertLegacyMemory(environmentID: environment,
            input: create(memoryID: memory, operationID: "00000000-0000-4000-8000-000000000050"))
        let first = try await client.listLegacyMemory(environmentID: environment,
            input: .init(memorySpaceId: space, limit: 1, includeQuarantined: true))
        let cursor = try #require(first.nextCursor)
        let second = try await client.listLegacyMemory(environmentID: environment,
            input: .init(memorySpaceId: space, limit: 1, cursor: cursor, includeQuarantined: true))
        #expect(first.items.first?.memoryId != second.items.first?.memoryId)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000053", memoryId: memory, expectedHeads: [try #require(created.revisionId)]))
        do {
            _ = try await client.listLegacyMemory(environmentID: environment,
                input: .init(memorySpaceId: space, limit: 1, cursor: cursor, includeQuarantined: true))
            Issue.record("A cursor must expire when the collection changes")
        } catch let error as GoatCoreLegacyMemoryError { #expect(error.code == .cursorExpired) }
    }
}
