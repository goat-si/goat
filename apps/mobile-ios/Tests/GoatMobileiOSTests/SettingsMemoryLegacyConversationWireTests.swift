import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory conversation patch wire values")
struct SettingsMemoryLegacyConversationWireTests {
    @Test func explicitNullIsRejectedAndEmptyPatchIsValid() throws {
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryConversationPatch.self, from: Data(#"{"memoryEnabled":null}"#.utf8))
        }
        let encoded = try JSONEncoder().encode(GoatCoreLegacyMemoryConversationPatch())
        let object = try #require(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        #expect(object.isEmpty)
    }
    @Test func emptyPreviewPatchLeavesSettingsUnchanged() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let first = try await client.subscribeLegacyMemoryConversationSettings(environmentID: environment)
        var initialIterator = first.makeAsyncIterator()
        let before = try #require(try await initialIterator.next())
        try await client.updateLegacyMemoryConversationSettings(environmentID: environment, patch: .init())
        let second = try await client.subscribeLegacyMemoryConversationSettings(environmentID: environment)
        var updatedIterator = second.makeAsyncIterator()
        #expect(try await updatedIterator.next() == before)
    }

}
