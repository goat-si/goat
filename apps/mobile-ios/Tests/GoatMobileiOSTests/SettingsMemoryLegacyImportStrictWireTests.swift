import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import strict wire values")
struct SettingsMemoryImportStrictWireTests {
    @Test func importRejectsExplicitNullOptionalOptIn() {
        let json = #"{"memorySpaceId":"00000000-0000-4000-8000-000000000001","action":"preview","sourceId":"00000000-0000-4000-8000-000000000025","includeTurnStartFit":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportInput.self, from: Data(json.utf8)) }
    }
    @Test func importRejectsUnknownIssueAndUnexpectedErrorField() {
        let item = #"{"sourceItemKey":"key-0","outcome":"rejected","issue":"unknown_issue","memoryId":null,"revisionId":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportItemResult.self, from: Data(item.utf8)) }
        let error = #"{"_tag":"MemoryImportRpcError","issue":"source_missing","privateDetail":"hidden"}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportError.self, from: Data(error.utf8)) }
    }
    @Test func importReceiptRequiresCanonicalIDs() {
        let json = #"{"operationId":"invalid","sourceId":"00000000-0000-4000-8000-000000000025","sessionId":"synthetic-session","sessionNewItems":0,"sessionBodyBytes":0,"state":"completed","items":[],"remaining":0}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportReceipt.self, from: Data(json.utf8)) }
    }
}
