import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy revert")
struct SettingsMemoryLegacyRevertTests {
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private let id = "00000000-0000-4000-8000-000000000002"

    private var revertInput: GoatCoreLegacyMemoryRevertInput {
        GoatCoreLegacyMemoryRevertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, resolutionId: "00000000-0000-4000-8000-000000000006", restoredRevisionId: "00000000-0000-4000-8000-000000000003",
            expectedHeads: ["00000000-0000-4000-8000-000000000004"])
    }

    @Test func goat2PhoneCannotInvokeLegacyRevert() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .resolutionHistory)
        try client.setPreviewLegacyMemoryAccess(environmentID: environment,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true))
        let input = revertInput
        do {
            _ = try await client.revertLegacyMemoryResolution(environmentID: environment, input: input)
            Issue.record("Legacy revert is unavailable on GOAT 2 phone frames")
        } catch { }
        let item = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
        #expect(item.revision?.revisionId == input.expectedHeads.first)
    }
    @Test func expiredFixtureDoesNotChangeTheMemory() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .resolutionHistory,
            legacyMemoryNow: { Date(timeIntervalSince1970: 949_363_200) })
        let input = revertInput
        let result = try await client.revertLegacyMemoryResolution(environmentID: environment, input: input)
        #expect(result.status == "revert_expired")
        let current = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
        #expect(current.revision?.revisionId == input.expectedHeads.first)
    }
    @Test func revertRequiresExactlyOneExpectedHead() {
        let input = GoatCoreLegacyMemoryRevertInput(memorySpaceId: "s", operationId: "o", memoryId: "m",
            resolutionId: "r", restoredRevisionId: "v", expectedHeads: [])
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(input) }
    }
    @Test func previewRevertIsFencedAndCannotRestoreAfterForget() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .resolutionHistory,
            legacyMemoryNow: { Date(timeIntervalSince1970: 947_894_400) })
        let request = revertInput
        let result = try await client.revertLegacyMemoryResolution(environmentID: environment, input: request)
        #expect(result.status == "accepted")
        let newHead = try #require(result.receipt?.revisionId)
        #expect(try await client.revertLegacyMemoryResolution(environmentID: environment, input: request) == result)
        let item = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id))
        #expect(item.revision?.revisionId == newHead)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: id, expectedHeads: [newHead]))
        let retry = GoatCoreLegacyMemoryRevertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000012",
            memoryId: id, resolutionId: request.resolutionId, restoredRevisionId: request.restoredRevisionId, expectedHeads: [newHead])
        let denied = try await client.revertLegacyMemoryResolution(environmentID: environment, input: retry)
        #expect(denied.status == "forgotten")
        let history = try await client.loadLegacyMemoryHistory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: id, limit: 20))
        #expect(history.revisions.allSatisfy { $0.payload == nil } && history.resolutions.allSatisfy { $0.payload == nil })
    }
}
