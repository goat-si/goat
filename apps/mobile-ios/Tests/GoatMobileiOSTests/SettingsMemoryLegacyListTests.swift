import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy list")
struct SettingsMemoryLegacyListTests {
    @Test func listRequiresAnExplicitNullableCursor() {
        let json = #"{"items":[],"projectionWatermark":1}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryPage.self, from: Data(json.utf8)) }
    }
}
