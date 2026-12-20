import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy list")
struct SettingsMemoryLegacyListTests {
    @Test func listRequiresAnExplicitNullableCursor() {
        let json = #"{"items":[],"projectionWatermark":1}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryPage.self, from: Data(json.utf8)) }
    }
    @Test func previewListReflectsForgetAndPreservesNullCursor() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let input = GoatCoreLegacyMemoryListInput(memorySpaceId: space, limit: 20, includeQuarantined: true)
        let first = try await client.listLegacyMemory(environmentID: environment, input: input)
        let item = try #require(first.items.first)
        #expect(item.status == "active" && item.payload?.text == "Synthetic memory body")
        let object = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(first)) as? [String: Any])
        #expect(object["nextCursor"] is NSNull)
        let head = try #require(item.revision?.revisionId)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: item.memoryId, expectedHeads: [head]))
        let after = try await client.listLegacyMemory(environmentID: environment, input: input)
        #expect(after.items.first?.status == "forgotten")
        #expect(after.items.first?.payload == nil)
    }
}
