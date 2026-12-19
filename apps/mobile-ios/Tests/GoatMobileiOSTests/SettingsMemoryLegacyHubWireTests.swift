import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory hub wire values")
struct SettingsMemoryLegacyHubWireTests {
    @Test func credentialResultRequiresExplicitNullAndValidView() {
        let missing = #"{"view":{"settings":{"mode":"disabled"},"version":1,"members":[]}}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryHubUpdateResult.self, from: Data(missing.utf8)) }
        let invalid = #"{"view":{"settings":{"mode":"disabled"},"version":1,"members":[{"environmentId":"one","credentialVersion":1,"status":"active","joinedAt":null}]},"credential":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryHubUpdateResult.self, from: Data(invalid.utf8)) }
    }
    @Test func insecureRemoteHubEndpointIsRejected() {
        let json = #"{"mode":"member","hubEnvironmentId":"hub","endpoint":"http://example.test","secretName":"memory-hub","memorySpaceId":null}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryHubSettings.self, from: Data(json.utf8)) }
    }
}
