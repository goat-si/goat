import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy sync status")
struct SettingsMemoryLegacyStatusTests {
    @Test func previewStatusUsesFixtureAndTracksPendingMutation() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init())
        #expect(status.state == "online" && status.memorySpaceId == space && status.pendingSync == 0)
        #expect(status.processing.receiveLag == nil && status.storage.growth.deltas.count == 18)
        let retainedStatus = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init(includeRetainedLocalSpaceId: true))
        #expect(retainedStatus.retainedLocalSpaceIdPresent && retainedStatus.retainedLocalSpaceId == nil)
        var wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(status)) as? [String: Any])
        #expect(wire["lastSuccessfulSyncAtUtc"] is NSNull)
        #expect(wire["retainedLocalSpaceId"] == nil)
        wire["retainedLocalSpaceId"] = NSNull()
        let retained = try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatus.self, from: JSONSerialization.data(withJSONObject: wire))
        let retainedWire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(retained)) as? [String: Any])
        #expect(retainedWire["retainedLocalSpaceId"] is NSNull)
        wire.removeValue(forKey: "memorySpaceId")
        let missing = try JSONSerialization.data(withJSONObject: wire)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatus.self, from: missing) }
        wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(status)) as? [String: Any])
        wire["lastHubSequence"] = 1
        let inconsistent = try JSONSerialization.data(withJSONObject: wire)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatus.self, from: inconsistent) }
        _ = try await client.upsertLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: "00000000-0000-4000-8000-000000000002",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil))
        let after = try await client.loadLegacyMemorySyncStatus(environmentID: environment, input: .init())
        #expect(after.pendingSync == 1)
    }

    @Test func optInsAreOmittedUnlessEnabled() throws {
        let plain = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(GoatCoreLegacyMemorySyncStatusInput())) as? [String: Any])
        #expect(plain.isEmpty)
        let invalid = Data(#"{"includeGenerationHold":false}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatusInput.self, from: invalid) }
    }
}
