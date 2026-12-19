import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy read")
struct SettingsMemoryLegacyReadTests {
    @Test func missingBindingFails() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        do {
            _ = try await client.readLegacyMemory(environmentID: "e", input: .init(memorySpaceId: "s", memoryId: "m"))
            Issue.record("Expected missing binding")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "readLegacyMemory"))
        } catch { Issue.record("Unexpected error: \(error)") }
    }
    @Test func rejectsForgottenItemsThatContainBodies() {
        let json = #"{"memorySpaceId":"s","memoryId":"m","pendingSync":false,"localAvailability":{"exposure":"forgotten","reasons":[],"deferred":[],"cleanupPending":false},"status":"forgotten","payload":{"text":"must not survive","evidence":[],"derivedFromMemoryRevisions":[]},"tombstone":{"memorySpaceId":"s","memoryId":"m","deleteOperationId":"o","deletingEnvironmentId":"e","deletedAtUtc":"2000-01-01T00:00:00Z","suppressedSourceKeys":[],"suppressedContent":[],"sourceExclusions":[]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryItem.self, from: Data(json.utf8)) }
    }
    @Test func previewReadTracksEditsAndHidesForgottenBody() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let input = GoatCoreLegacyMemoryReadInput(memorySpaceId: space, memoryId: id)
        let original = try await client.readLegacyMemory(environmentID: environment, input: input)
        #expect(original.status == "active")
        #expect(original.payload?.text == "Synthetic memory body")
        let encoded = try JSONEncoder().encode(original)
        #expect(try JSONDecoder().decode(GoatCoreLegacyMemoryItem.self, from: encoded) == original)
        let head = try #require(original.revision?.revisionId)
        let update = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, expectedHeads: [head], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []),
            baseBoundary: nil)
        let receipt = try await client.upsertLegacyMemory(environmentID: environment, input: update)
        let current = try await client.readLegacyMemory(environmentID: environment, input: input)
        #expect(current.payload?.text == "Updated synthetic body")
        #expect(current.revision?.revisionId == receipt.revisionId)
        let forgotten = GoatCoreLegacyMemoryForgetInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000011",
            memoryId: id, expectedHeads: [try #require(receipt.revisionId)])
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: forgotten)
        let after = try await client.readLegacyMemory(environmentID: environment, input: input)
        #expect(after.status == "forgotten")
        #expect(after.payload == nil)
    }
}
