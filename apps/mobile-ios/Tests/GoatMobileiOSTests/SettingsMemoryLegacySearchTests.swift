import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy search")
struct SettingsMemoryLegacySearchTests {
    @Test func previewSearchStopsReturningForgottenContent() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let search = GoatCoreLegacyMemorySearchInput(memorySpaceId: space, limit: 20, query: "Synthetic")
        let first = try await client.searchLegacyMemory(environmentID: environment, input: search)
        let item = try #require(first.items.first)
        #expect(first.nextCursor == nil && item.payload?.text == "Synthetic memory body")
        let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(first)) as? [String: Any])
        #expect(encoded["nextCursor"] is NSNull)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: item.memoryId,
            expectedHeads: [try #require(item.revision?.revisionId)]))
        let after = try await client.searchLegacyMemory(environmentID: environment, input: search)
        #expect(after.nextCursor == nil && after.items.isEmpty)
    }
}
