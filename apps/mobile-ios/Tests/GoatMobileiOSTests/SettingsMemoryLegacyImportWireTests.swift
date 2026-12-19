import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import wire negatives")
struct SettingsMemoryImportWireTests {
    @Test func rejectedOrSuppressedPreviewCannotExposeTitle() {
        let json = #"{"sourceItemKey":"item","byteCount":10,"mappingRequired":false,"title":"secret","issue":"secret_detected"}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryImportPreviewItem.self, from: Data(json.utf8))
        }
    }
    @Test func completedReceiptRequiresNoRemainingItems() {
        let json = #"{"operationId":"00000000-0000-4000-8000-000000000010","sourceId":"00000000-0000-4000-8000-000000000025","sessionId":"synthetic-session","sessionNewItems":0,"sessionBodyBytes":0,"state":"completed","items":[],"remaining":1}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryImportReceipt.self, from: Data(json.utf8))
        }
    }
    @Test func previewOptInCannotEncodeFalse() {
        let input = GoatCoreLegacyMemoryImportInput.preview(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            sourceId: "00000000-0000-4000-8000-000000000025", includeTurnStartFit: false)
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(input) }
    }
    @Test func importItemRequiresExplicitNullableIDs() {
        let json = #"{"sourceItemKey":"key-0","outcome":"created"}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryImportItemResult.self, from: Data(json.utf8))
        }
    }
    @Test func importCapacityErrorRequiresDetails() {
        let json = #"{"_tag":"MemoryImportRpcError","issue":"capacity_exceeded"}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryImportError.self, from: Data(json.utf8))
        }
    }

}
