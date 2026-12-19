import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy changes")
struct SettingsMemoryLegacyChangesTests {
    @Test func previewSignalsEditsAndForgetsInOrder() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let stream = try await client.subscribeLegacyMemoryChanges(environmentID: environment, memorySpaceID: space)
        let edit = GoatCoreLegacyMemoryUpsertInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, expectedHeads: ["00000000-0000-4000-8000-000000000004"], scope: .user, assertionKind: "fact",
            payload: .init(text: "Updated synthetic body", evidence: [.init(origin: "user", messageIds: [])], derivedFromMemoryRevisions: []), baseBoundary: nil)
        let receipt = try await client.upsertLegacyMemory(environmentID: environment, input: edit)
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: id, expectedHeads: [try #require(receipt.revisionId)]))
        let events = try await withThrowingTaskGroup(of: [GoatCoreLegacyMemoryChangeSignal].self) { group in
            group.addTask {
                var iterator = stream.makeAsyncIterator()
                guard let first = try await iterator.next(), let second = try await iterator.next() else { return [] }
                return [first, second]
            }
            // discipline-allow: test-fixed-sleep Bounds an in-process stream wait; no child process is started.
            group.addTask { try await Task.sleep(for: .seconds(15)); return [] }
            let value = try await group.next() ?? []
            group.cancelAll()
            return value
        }
        #expect(events.count == 2)
        if events.count == 2 {
            #expect(events[0].kind == "upsert" && events[0].memoryId == id && events[0].projectionWatermark == 2)
            #expect(events[1].kind == "forget" && events[1].memoryId == id && events[1].projectionWatermark == 3)
        }
    }
}
