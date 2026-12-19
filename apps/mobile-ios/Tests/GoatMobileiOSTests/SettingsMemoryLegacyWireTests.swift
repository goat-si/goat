import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy wire negatives")
struct SettingsMemoryLegacyWireTests {
    @Test func resetChangeRejectsAnExtraNullMemoryId() {
        let json = #"{"memorySpaceId":"s","projectionWatermark":1,"kind":"reset","memoryId":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryChangeSignal.self, from: Data(json.utf8)) }
    }
    @Test func receiptRequiresNullableRevisionField() {
        let json = #"{"operationId":"o","memoryId":"m","outcome":"deleted","pendingSync":true}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryMutationReceipt.self, from: Data(json.utf8)) }
    }

    @Test func deferredStatusRequiresNullableFields() {
        let json = #"{"kind":"scanner","state":"ready","generation":0}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryDeferredStatus.self, from: Data(json.utf8)) }
    }

    @Test func upsertRequiresNullableBaseBoundary() throws {
        let input = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: "s", operationId: "o", memoryId: "m", expectedHeads: [],
            scope: .user, assertionKind: "fact", payload: .init(text: "x", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil)
        var object = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(input)) as? [String: Any])
        object.removeValue(forKey: "baseBoundary")
        let data = try JSONSerialization.data(withJSONObject: object)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryUpsertInput.self, from: data) }
    }

    @Test func repositoryBindingRejectsExplicitKey() {
        let json = #"{"memorySpaceId":"s","project":{"environmentId":"e","projectId":"p"},"projectKey":null,"repositoryKey":{"kind":"explicit","sharedProjectId":"x"},"version":1}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryProjectBinding.self, from: Data(json.utf8)) }
    }

    @Test func encodingRejectedReceiptWithoutFailureCodeFails() {
        let receipt = GoatCoreLegacyMemoryMutationReceipt(operationId: "o", memoryId: "m", outcome: "rejected", revisionId: nil, pendingSync: false)
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(receipt) }
    }

    @Test func decodingRejectedReceiptWithoutFailureCodeFails() {
        let json = #"{"operationId":"o","memoryId":"m","outcome":"rejected","revisionId":null,"pendingSync":false}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryMutationReceipt.self, from: Data(json.utf8)) }
    }
}
