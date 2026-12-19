import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy upsert")
struct SettingsMemoryLegacyUpsertTests {
    @Test func previewDoesNotInventImportProvenance() async throws {
        let client = PreviewGoatCoreClient()
        let input = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: "00000000-0000-4000-8000-000000000002",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Imported synthetic body", evidence: [.init(origin: "import", messageIds: [], importSourceId: "00000000-0000-4000-8000-000000000025")], derivedFromMemoryRevisions: []),
            baseBoundary: nil)
        do {
            _ = try await client.upsertLegacyMemory(environmentID: "synthetic-selected-tunnel", input: input)
            Issue.record("Preview must not claim an import it cannot represent")
        } catch { }
    }
    @Test func previewEditFencesThePriorRevisionAndReplays() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let input = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: "00000000-0000-4000-8000-000000000002",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []),
            baseBoundary: nil)
        let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(input)) as? [String: Any])
        #expect(wire["baseBoundary"] is NSNull)
        #expect((wire["scope"] as? [String: String])?["kind"] == "user")
        let receipt = try await client.upsertLegacyMemory(environmentID: environment, input: input)
        #expect(receipt.outcome == "accepted")
        let revision = try #require(receipt.revisionId)
        #expect(try await client.upsertLegacyMemory(environmentID: environment, input: input) == receipt)
        let stale = GoatCoreLegacyMemoryForgetInput(memorySpaceId: input.memorySpaceId,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: input.memoryId, expectedHeads: input.expectedHeads)
        do {
            _ = try await client.forgetLegacyMemory(environmentID: environment, input: stale)
            Issue.record("The prior revision must no longer authorize forget")
        } catch { }
        let current = GoatCoreLegacyMemoryForgetInput(memorySpaceId: input.memorySpaceId,
            operationId: "00000000-0000-4000-8000-000000000012", memoryId: input.memoryId, expectedHeads: [revision])
        let forgotten = try await client.forgetLegacyMemory(environmentID: environment, input: current)
        #expect(forgotten.outcome == "deleted")
        do {
            _ = try await client.upsertLegacyMemory(environmentID: environment, input: input)
            Issue.record("A replay must not restore forgotten content")
        } catch { }
    }
}
