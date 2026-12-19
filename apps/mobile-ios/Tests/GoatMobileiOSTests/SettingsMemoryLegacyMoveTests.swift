import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy move")
struct SettingsMemoryLegacyMoveTests {
    @Test func previewMoveChecksScopeVersionAndSupportsReceiptLookup() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let target = GoatCoreLegacyMemoryScope.project(projectKey: .explicit(sharedProjectId: "move-key"))
        let input = GoatCoreLegacyMemoryMoveInput(memorySpaceId: space, memoryId: id,
            operationId: "00000000-0000-4000-8000-000000000010", expectedHeads: ["00000000-0000-4000-8000-000000000004"],
            expectedScopeVersion: 0, fromScope: .user, toScope: target)
        let lookup = GoatCoreLegacyMemoryMoveRequest.receiptFor(input)
        let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(lookup)) as? [String: Any])
        #expect(encoded["receiptFor"] is [String: Any])
        let result = try await client.moveLegacyMemory(environmentID: environment, request: .move(input))
        #expect(result.outcome == "accepted")
        #expect(try await client.moveLegacyMemory(environmentID: environment, request: lookup) == result)
        let item = try await client.readLegacyMemory(environmentID: environment,
            input: .init(memorySpaceId: space, memoryId: id, includeScopeVersion: true))
        #expect(item.scope == target && item.scopeVersion == 1)
        let stale = GoatCoreLegacyMemoryMoveInput(memorySpaceId: space, memoryId: id,
            operationId: "00000000-0000-4000-8000-000000000011", expectedHeads: input.expectedHeads,
            expectedScopeVersion: 0, fromScope: .user, toScope: target)
        do {
            _ = try await client.moveLegacyMemory(environmentID: environment, request: .move(stale))
            Issue.record("A stale scope version must fail")
        } catch { }
    }
}
