import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy sync status")
struct SettingsMemoryLegacyStatusTests {
    @Test func optInsAreOmittedUnlessEnabled() throws {
        let plain = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(GoatCoreLegacyMemorySyncStatusInput())) as? [String: Any])
        #expect(plain.isEmpty)
        let invalid = Data(#"{"includeGenerationHold":false}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemorySyncStatusInput.self, from: invalid) }
    }
}
