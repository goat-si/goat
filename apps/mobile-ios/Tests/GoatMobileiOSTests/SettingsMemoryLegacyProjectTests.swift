import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy project binding")
struct SettingsMemoryLegacyProjectTests {
    @Test func projectKeysPreserveBothWireVariants() throws {
        for key in [GoatCoreLegacyMemoryProjectKey.repository(groupingKey: "repo-key"), .explicit(sharedProjectId: "shared")] {
            let data = try JSONEncoder().encode(key)
            #expect(try JSONDecoder().decode(GoatCoreLegacyMemoryProjectKey.self, from: data) == key)
        }
    }

    @Test func nullableProjectBindingsRemainNullOnTheWire() throws {
        let json = #"{"memorySpaceId":"s","project":{"environmentId":"e","projectId":"p"},"projectKey":null,"repositoryKey":null,"version":1}"#
        let binding = try JSONDecoder().decode(GoatCoreLegacyMemoryProjectBinding.self, from: Data(json.utf8))
        let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(binding)) as? [String: Any])
        #expect(wire["projectKey"] is NSNull)
        #expect(wire["repositoryKey"] is NSNull)
        let missing = #"{"memorySpaceId":"s","project":{"environmentId":"e","projectId":"p"},"repositoryKey":null,"version":1}"#
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryProjectBinding.self, from: Data(missing.utf8)) }
    }
}
