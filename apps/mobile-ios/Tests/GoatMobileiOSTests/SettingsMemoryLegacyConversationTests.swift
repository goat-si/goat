import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy conversation settings")
struct SettingsMemoryLegacyConversationTests {
    @Test func previewPatchChangesOnlyRequestedSetting() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeLegacyMemoryConversationSettings(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        let initial = try #require(try await iterator.next())
        try await client.updateLegacyMemoryConversationSettings(environmentID: environment,
            patch: .init(memoryEnabled: false))
        let updated = try #require(try await iterator.next())
        #expect(updated.memoryEnabled == false)
        #expect(updated.conversationMemoryEnabled == initial.conversationMemoryEnabled)
        #expect(updated.enableAgentMemoryAccess == initial.enableAgentMemoryAccess)
    }
    @Test func updateRequiresSettingsWrite() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        do {
            try await client.updateLegacyMemoryConversationSettings(environmentID: environment, patch: .init(memoryEnabled: false))
            Issue.record("Expected a permission failure")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError { #expect(error.requiredPermission == "settings:write") }
    }
}
