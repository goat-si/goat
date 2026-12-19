import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory suggestion forget")
struct SettingsMemoryLegacySuggestionForgetTests {
    @Test func forgettingAMemoryClearsItsSuggestion() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let suggestions = try await client.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        let suggestion = try #require(suggestions.first)
        let create = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000061", memoryId: suggestion.suggestionId, expectedHeads: [],
            scope: .user, assertionKind: "fact", payload: .init(text: "Synthetic words to review",
                evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil)
        let created = try await client.upsertLegacyMemory(environmentID: environment, input: create)
        let revision = try #require(created.revisionId)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000062", memoryId: suggestion.suggestionId, expectedHeads: [revision]))
        let after = try await client.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        #expect(after.isEmpty)
    }
}
