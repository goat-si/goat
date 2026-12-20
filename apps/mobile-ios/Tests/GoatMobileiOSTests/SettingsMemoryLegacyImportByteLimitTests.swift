import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory import byte limit")
struct SettingsMemoryLegacyImportByteLimitTests {
    @Test func discoveryRejectsAnOversizedResultWithinItemCount() throws {
        let profile: [String: Any] = ["sourceId": "00000000-0000-4000-8000-000000000025", "format": "codex",
                                      "parserVersion": "1", "profile": "synthetic", "label": String(repeating: "a", count: 600)]
        let data = try JSONSerialization.data(withJSONObject: ["action": "discover", "sources": Array(repeating: profile, count: 128)])
        #expect(data.count > 65536)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryImportResult.self, from: data) }
    }
    @Test func applyRejectsAnOversizedEncodedRequest() {
        let scope = GoatCoreLegacyMemoryScope.thread(thread: .init(environmentId: "synthetic-selected-tunnel",
            threadId: String(repeating: "t", count: 70000)), projectKey: nil)
        let input = GoatCoreLegacyMemoryImportInput.apply(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            sourceId: "00000000-0000-4000-8000-000000000025", sessionId: "synthetic-session",
            operationId: "00000000-0000-4000-8000-000000000010",
            items: [.init(sourceItemKey: "key-0", sourceFingerprint: String(repeating: "a", count: 64), scope: scope)])
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(input) }
    }

}
