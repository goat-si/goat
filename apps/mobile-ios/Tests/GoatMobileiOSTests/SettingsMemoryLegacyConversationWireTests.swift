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
}
