import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import result limits")
struct SettingsMemoryLegacyImportLimitsTests {
    @Test func discoveryRejectsMoreThan128Profiles() throws {
        let profile: [String: Any] = ["sourceId": "00000000-0000-4000-8000-000000000025", "format": "codex",
                                      "parserVersion": "1", "profile": "synthetic", "label": "Synthetic"]
        let data = try JSONSerialization.data(withJSONObject: ["action": "discover", "sources": Array(repeating: profile, count: 129)])
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportResult.self, from: data) }
    }
    @Test func previewTitleLimitAndResultActionFieldsAreEnforced() throws {
        let item: [String: Any] = ["sourceItemKey": "key-0", "byteCount": 1, "mappingRequired": false,
                                   "title": String(repeating: "a", count: 257)]
        let data = try JSONSerialization.data(withJSONObject: item)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportPreviewItem.self, from: data) }
        let extra = #"{"action":"discover","sources":[],"sessionId":"unexpected"}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportResult.self, from: Data(extra.utf8)) }
    }
}
