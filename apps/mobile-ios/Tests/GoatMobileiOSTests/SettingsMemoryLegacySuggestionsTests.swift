import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy suggestions")
struct SettingsMemoryLegacySuggestionsTests {
    @Test func refusedSuggestionRequiresReason() {
        let json = #"{"status":"refused"}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemorySuggestionAcceptResult.self, from: Data(json.utf8))
        }
    }
}
