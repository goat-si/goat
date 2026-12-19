import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy create")
struct SettingsMemoryLegacyCreateTests {
    @Test func newlyCreatedMemoryCanBeReadListedAndForgotten() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let memory = "00000000-0000-4000-8000-000000000045"
        let operation = "00000000-0000-4000-8000-000000000046"
        let input = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space, operationId: operation, memoryId: memory,
            expectedHeads: [], scope: .user, assertionKind: "fact", payload: .init(text: "Synthetic created memory", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil)
        let receipt = try await client.upsertLegacyMemory(environmentID: environment, input: input)
        #expect(receipt.memoryId == memory)
        let read = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memory))
        #expect(read.payload?.text == "Synthetic created memory")
        #expect(try await client.upsertLegacyMemory(environmentID: environment, input: input) == receipt)
        let page = try await client.listLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, limit: 20, includeQuarantined: true))
        #expect(page.items.contains { $0.memoryId == memory && $0.status == "active" })
        let revision = try #require(receipt.revisionId)
        let edit = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000048", memoryId: memory, expectedHeads: [revision],
            scope: .user, assertionKind: "fact", payload: .init(text: "Synthetic edited memory", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil)
        let edited = try await client.upsertLegacyMemory(environmentID: environment, input: edit)
        let editedRevision = try #require(edited.revisionId)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000047", memoryId: memory, expectedHeads: [editedRevision]))
        let forgotten = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memory))
        #expect(forgotten.status == "forgotten" && forgotten.payload == nil)
        let history = try await client.loadLegacyMemoryHistory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memory, limit: 20))
        #expect(!history.revisions.isEmpty && history.revisions.allSatisfy { $0.payload == nil })
        let search = try await client.searchLegacyMemory(environmentID: environment,
            input: .init(memorySpaceId: space, limit: 20, query: "Synthetic edited memory"))
        #expect(!search.items.contains { $0.memoryId == memory })
    }
}
