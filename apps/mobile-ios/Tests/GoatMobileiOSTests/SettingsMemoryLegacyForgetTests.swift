import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy forget")
struct SettingsMemoryLegacyForgetTests {
    @Test func previewForgetsFixtureOnceAndReplaysTheReceipt() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let input = GoatCoreLegacyMemoryForgetInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: "00000000-0000-4000-8000-000000000002",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"])
        let receipt = try await client.forgetLegacyMemory(environmentID: environment, input: input)
        #expect(receipt.outcome == "deleted")
        #expect(receipt.revisionId == nil && receipt.pendingSync)
        let object = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(receipt)) as? [String: Any])
        #expect(object["revisionId"] is NSNull)
        #expect(try await client.forgetLegacyMemory(environmentID: environment, input: input) == receipt)
        let stale = GoatCoreLegacyMemoryForgetInput(memorySpaceId: input.memorySpaceId,
            operationId: "00000000-0000-4000-8000-000000000006", memoryId: input.memoryId, expectedHeads: input.expectedHeads)
        do {
            _ = try await client.forgetLegacyMemory(environmentID: environment, input: stale)
            Issue.record("A stale forget must fail")
        } catch { }
    }

    @Test func missingBindingFails() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        let input = GoatCoreLegacyMemoryForgetInput(memorySpaceId: "s", operationId: "o", memoryId: "m", expectedHeads: [])
        do {
            _ = try await client.forgetLegacyMemory(environmentID: "e", input: input)
            Issue.record("Expected missing binding")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "forgetLegacyMemory"))
        } catch { Issue.record("Unexpected error: \(error)") }
    }
}
