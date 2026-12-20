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

    @Test func previewProjectBindingUsesCompareAndSwap() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let project = GoatCoreLegacyMemoryProjectRef(environmentId: environment, projectId: "synthetic-project")
        let get = GoatCoreLegacyMemoryProjectBindingGetInput(memorySpaceId: "00000000-0000-4000-8000-000000000001", project: project)
        let original = try await client.loadLegacyMemoryProjectBinding(environmentID: environment, input: get)
        #expect(original.version == 2)
        #expect(original.projectKey == .repository(groupingKey: "repo-key"))
        let change = GoatCoreLegacyMemoryProjectBindingUpdateInput(memorySpaceId: get.memorySpaceId, project: project,
            requestId: "00000000-0000-4000-8000-000000000005", expectedVersion: original.version,
            action: .setExplicit(sharedProjectId: "synthetic-shared"))
        let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(change)) as? [String: Any])
        #expect(wire["action"] as? String == "setExplicit")
        #expect(wire["sharedProjectId"] as? String == "synthetic-shared")
        let result = try await client.updateLegacyMemoryProjectBinding(environmentID: environment, input: change)
        #expect(result.binding.version == 3)
        #expect(result.binding.projectKey == .explicit(sharedProjectId: "synthetic-shared"))
        let replay = try await client.updateLegacyMemoryProjectBinding(environmentID: environment, input: change)
        #expect(replay == result)
        let stale = GoatCoreLegacyMemoryProjectBindingUpdateInput(memorySpaceId: get.memorySpaceId, project: project,
            requestId: "00000000-0000-4000-8000-000000000006", expectedVersion: original.version, action: .useRepository)
        do {
            _ = try await client.updateLegacyMemoryProjectBinding(environmentID: environment, input: stale)
            Issue.record("A stale binding version must fail")
        } catch { }
        let current = try await client.loadLegacyMemoryProjectBinding(environmentID: environment, input: get)
        #expect(current.version == 3)
    }
}
