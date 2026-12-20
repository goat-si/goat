import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy history")
struct SettingsMemoryLegacyHistoryTests {
    @Test func historyRequiresExplicitNullTombstoneAndCursor() {
        let json = #"{"memoryId":"m","revisions":[],"resolutions":[],"reports":[],"revertResults":[],"localAvailability":{"exposure":"visible","reasons":[],"deferred":[],"cleanupPending":false}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryHistoryPage.self, from: Data(json.utf8)) }
    }
    @Test func previewHistoryKeepsPriorRevisionThenHidesBodiesAfterForget() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let input = GoatCoreLegacyMemoryHistoryInput(memorySpaceId: space, memoryId: id, limit: 20)
        let edit = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []),
            baseBoundary: nil)
        let receipt = try await client.upsertLegacyMemory(environmentID: environment, input: edit)
        let history = try await client.loadLegacyMemoryHistory(environmentID: environment, input: input)
        #expect(history.revisions.contains { $0.payload?.text == "Synthetic memory body" })
        let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(history)) as? [String: Any])
        #expect(wire["tombstone"] is NSNull && wire["nextCursor"] is NSNull)
        var unsafe = wire
        unsafe["localAvailability"] = ["exposure": "forgotten", "reasons": [], "deferred": [], "cleanupPending": false]
        let malformed = try JSONSerialization.data(withJSONObject: unsafe)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryHistoryPage.self, from: malformed) }
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: id, expectedHeads: [try #require(receipt.revisionId)]))
        let after = try await client.loadLegacyMemoryHistory(environmentID: environment, input: input)
        #expect(after.tombstone != nil && after.localAvailability.exposure == "forgotten")
        #expect(after.revisions.allSatisfy { $0.payload == nil })
    }

    @Test func encodingHiddenHistoryWithBodiesFails() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        _ = try await client.upsertLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: id,
            expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil))
        let history = try await client.loadLegacyMemoryHistory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id, limit: 20))
        let hidden = GoatCoreLegacyMemoryHistoryPage(memoryId: id, revisions: history.revisions, resolutions: [], tombstone: nil,
            reports: [], revertResults: [], localAvailability: .init(exposure: "forgotten", reasons: [], deferred: [], cleanupPending: false), nextCursor: nil)
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(hidden) }
    }
}
