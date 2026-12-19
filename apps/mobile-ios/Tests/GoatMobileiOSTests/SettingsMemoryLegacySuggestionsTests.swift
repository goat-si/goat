import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy suggestions")
struct SettingsMemoryLegacySuggestionsTests {
    @Test func acceptChangesFixtureToPendingAndDismissHidesIt() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let initial = try await client.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        guard let item = initial.first else { Issue.record("Expected the synthetic suggestion"); return }
        #expect(item.state == .pending)
        let accepted = try await client.acceptLegacyMemorySuggestion(environmentID: environment, memorySpaceID: space, suggestionID: item.suggestionId)
        #expect(accepted.status == .pending)
        let accepting = try await client.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        #expect(accepting.first?.state == .accepting)
        let dismissClient = PreviewGoatCoreClient()
        try await dismissClient.dismissLegacyMemorySuggestion(environmentID: environment, memorySpaceID: space, suggestionID: item.suggestionId)
        let remaining = try await dismissClient.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        #expect(remaining.isEmpty)
    }
    @Test func suggestionMutationRequiresMemoryWrite() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read"], proxiedByHub: false, isGoat2Pen: false))
        let items = try await client.listLegacyMemorySuggestions(environmentID: environment, memorySpaceID: space)
        let item = try #require(items.first)
        do {
            _ = try await client.acceptLegacyMemorySuggestion(environmentID: environment, memorySpaceID: space, suggestionID: item.suggestionId)
            Issue.record("Expected a memory:write authorization failure")
        } catch let error as GoatCoreLegacyMemoryAuthorizationError { #expect(error.requiredPermission == "memory:write") }
    }
    @Test func refusedSuggestionRequiresReason() {
        let json = #"{"status":"refused"}"#
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(GoatCoreLegacyMemorySuggestionAcceptResult.self, from: Data(json.utf8))
        }
    }

}
