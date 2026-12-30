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
}
