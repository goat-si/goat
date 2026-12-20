import Foundation
import Testing
@testable import GoatMobileiOSCore

/// The macOS 27.2 / iOS 27 Foundation runtime lacks the weakly linked `Date.<=` and `Date.>=` (see
/// TrunkDateComparisonTests). These run the Memory paths that compare dates, so a reintroduced operator crashes here.
@Suite("Settings Memory revert window dates")
struct SettingsMemoryDateComparisonTests {
    private let environment = "synthetic-selected-tunnel"
    private let space = "00000000-0000-4000-8000-000000000001"
    private let memoryID = "00000000-0000-4000-8000-000000000002"
    /// The fixture's revertDeadlineUtc, 2000-01-31T00:00:00.000Z.
    private let deadline = Date(timeIntervalSince1970: 949_276_800)

    private func presentation(now: Date) async throws -> SettingsMemoryLegacyPresentation.RevertPresentation {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .resolutionHistory)
        let item = try await client.readLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space, memoryId: memoryID))
        let history = try await client.loadLegacyMemoryHistory(environmentID: environment,
            input: .init(memorySpaceId: space, memoryId: memoryID, limit: 20))
        let entry = try #require(history.resolutions.first)
        return SettingsMemoryLegacyPresentation.presentRevert(item: item, entry: entry, history: history, now: now)
    }

    @Test func revertWindowNeedsHubConfirmationFromTheDeadlineOn() async throws {
        let hint = "The hub needs to confirm the revert window"
        #expect(try await presentation(now: deadline.addingTimeInterval(-1)).timeNotice == nil)
        #expect(try await presentation(now: deadline).timeNotice == hint)
        #expect(try await presentation(now: deadline.addingTimeInterval(1)).timeNotice == hint)
    }

    @Test func previewRevertExpiresAtTheDeadline() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .resolutionHistory, legacyMemoryNow: { [deadline] in deadline })
        let input = GoatCoreLegacyMemoryRevertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: memoryID, resolutionId: "00000000-0000-4000-8000-000000000006",
            restoredRevisionId: "00000000-0000-4000-8000-000000000003", expectedHeads: ["00000000-0000-4000-8000-000000000004"])
        let result = try await client.revertLegacyMemoryResolution(environmentID: environment, input: input)
        #expect(result.status == "revert_expired")
    }
}
