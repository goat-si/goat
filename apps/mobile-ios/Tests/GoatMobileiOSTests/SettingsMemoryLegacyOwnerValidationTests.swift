import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory owner policy validation")
struct SettingsMemoryLegacyOwnerValidationTests {
    @Test func malformedPolicyInputIsRejectedBeforeRevisionCheck() async throws {
        let client = PreviewGoatCoreClient()
        let input = GoatCoreLegacyMemoryOwnerPolicyUpdateInput(requestId: "invalid", expectedVersion: -1,
            allowedRequesterEnvironmentIds: ["requester"])
        do {
            _ = try await client.updateLegacyMemoryOwnerPolicy(environmentID: "synthetic-selected-tunnel", input: input)
            Issue.record("Malformed policy input must fail")
        } catch let error as GoatCoreLegacyMemoryError {
            #expect(error.code == .invalidOutput)
        } catch {
            Issue.record("Expected a structured invalid_output error")
        }
    }
    @Test func invalidPolicyInputIsNotAcceptedFromWire() {
        let json = #"{"requestId":"invalid","expectedVersion":-1,"allowedRequesterEnvironmentIds":["requester"]}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyUpdateInput.self, from: Data(json.utf8))
        }
    }
    @Test func invalidRevokeAcknowledgementIsRejected() {
        let json = #"{"memorySpaceId":"00000000-0000-4000-8000-000000000001","ownerEnvironmentId":"owner","requesterEnvironmentId":"requester","removalEpoch":3,"revokedThroughEpoch":2}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerRevokeAck.self, from: Data(json.utf8))
        }
    }
    @Test func ownerPolicyRejectsInvalidSpaceIdentifier() {
        let json = #"{"version":1,"revocationPropagation":"acknowledged","policy":{"allowedRequesterEnvironmentIds":["requester"],"ownerPolicyEpoch":1,"removals":[],"enrollments":[{"memorySpaceId":"invalid","ownerEnvironmentId":"owner","requesterEnvironmentId":"requester","ownerPolicyEpoch":1,"state":"active"}]}}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyView.self, from: Data(json.utf8))
        }
    }

    @Test func invalidRevokeAcknowledgementCannotBeEncoded() {
        let ack = GoatCoreLegacyMemoryOwnerRevokeAck(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            ownerEnvironmentId: "owner", requesterEnvironmentId: "requester", removalEpoch: 3, revokedThroughEpoch: 2)
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(ack) }
    }
    @Test func validRevokeAcknowledgementRoundTrips() throws {
        let ack = GoatCoreLegacyMemoryOwnerRevokeAck(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            ownerEnvironmentId: "owner", requesterEnvironmentId: "requester", removalEpoch: 3, revokedThroughEpoch: 4)
        let data = try JSONEncoder().encode(ack)
        #expect(try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerRevokeAck.self, from: data) == ack)
    }

    @Test func ownerUpdateRejectsDuplicateRequesters() {
        let json = #"{"requestId":"00000000-0000-4000-8000-000000000010","expectedVersion":3,"allowedRequesterEnvironmentIds":["requester","requester"]}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyUpdateInput.self, from: Data(json.utf8))
        }
    }

    @Test func validOwnerPolicyRoundTrips() throws {
        let json = #"{"version":1,"revocationPropagation":"acknowledged","policy":{"allowedRequesterEnvironmentIds":["requester"],"ownerPolicyEpoch":1,"removals":[],"enrollments":[{"memorySpaceId":"00000000-0000-4000-8000-000000000001","ownerEnvironmentId":"owner","requesterEnvironmentId":"requester","ownerPolicyEpoch":1,"state":"active"}]}}"#
        let policy = try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyView.self, from: Data(json.utf8))
        #expect(try JSONDecoder().decode(GoatCoreLegacyMemoryOwnerPolicyView.self, from: JSONEncoder().encode(policy)) == policy)
    }

}
