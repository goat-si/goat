import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory configured model feed")
struct SettingsMemoryLegacyConversationModelTests {
    @Test func configuredModelChangesArePublished() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let stream = try await client.subscribeLegacyMemoryConversationSettings(environmentID: environment)
        var iterator = stream.makeAsyncIterator()
        _ = try #require(try await iterator.next())
        let selection = GoatCoreLegacyMemoryModelSelection(instanceId: "codex", model: "synthetic-model", options: nil)
        try client.setPreviewLegacyMemoryConfiguredModel(environmentID: environment, selection: selection)
        let next = try #require(try await iterator.next())
        #expect(next.configuredModelSelection == selection)
    }
}
