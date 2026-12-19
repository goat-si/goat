import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy report retry")
struct SettingsMemoryLegacyReportTests {
    @Test func reportRetryRequestAndResultPreserveWireFields() throws {
        let input = GoatCoreLegacyMemoryReportResetInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            environmentId: "synthetic-selected-tunnel", reportIds: [String(repeating: "a", count: 64)])
        let data = try JSONEncoder().encode(input)
        let object = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(object["memorySpaceId"] as? String == input.memorySpaceId)
        #expect(object["environmentId"] as? String == input.environmentId)
        #expect(object["reportIds"] as? [String] == input.reportIds)
        let result = try JSONDecoder().decode(GoatCoreLegacyMemoryReportResetResult.self,
            from: Data(#"{"resetCount":0,"unchangedCount":1}"#.utf8))
        #expect(result.resetCount == 0 && result.unchangedCount == 1)
    }

    @Test func missingProductionBindingFails() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        let input = GoatCoreLegacyMemoryReportResetInput(memorySpaceId: "space", environmentId: "env", reportIds: ["report"])
        do {
            _ = try await client.resetLegacyMemoryReportAttempts(environmentID: "env", input: input)
            Issue.record("Expected missing binding")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "resetLegacyMemoryReportAttempts"))
        } catch { Issue.record("Unexpected error: \(error)") }
    }

    @Test func previewUsesTheReportRetryFixture() async throws {
        let client = PreviewGoatCoreClient()
        let input = GoatCoreLegacyMemoryReportResetInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            environmentId: "synthetic-selected-tunnel", reportIds: [String(repeating: "a", count: 64)])
        let result = try await client.resetLegacyMemoryReportAttempts(environmentID: input.environmentId, input: input)
        #expect(result.resetCount == 0 && result.unchangedCount == 1)
    }
}
