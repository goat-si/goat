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
}
