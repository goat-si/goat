import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy source")
struct SettingsMemoryLegacySourceTests {
    @Test func missingBindingFails() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        let request = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: "s", memoryId: "m", limit: 20,
            sourceThread: .init(environmentId: "e", threadId: "t"), messageIds: ["message"])
        do {
            _ = try await client.readLegacyMemorySource(environmentID: "e", input: request)
            Issue.record("Expected missing binding")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "readLegacyMemorySource"))
        } catch { Issue.record("Unexpected error: \(error)") }
    }
    @Test func previewSourceRequiresMatchingEvidenceAndClosesAfterForget() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .threadEvidence)
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let sourceThread = GoatCoreLegacyMemoryThreadRef(environmentId: environment, threadId: "synthetic-source-thread")
        let request = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: sourceThread, messageIds: ["synthetic-message"])
        let source = try await client.readLegacyMemorySource(environmentID: environment, input: request)
        #expect(source.messages.first?.text == "Synthetic original body")
        let wire = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(source)) as? [String: Any])
        #expect(wire["nextCursor"] is NSNull)
        let wrong = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: .init(environmentId: "other", threadId: sourceThread.threadId), messageIds: request.messageIds)
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: wrong)
            Issue.record("A cross-environment source must not be read")
        } catch { }
        let unknown = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: sourceThread, messageIds: ["unknown-message"])
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: unknown)
            Issue.record("A message outside the fixture evidence must not be read")
        } catch { }
        client.forcedError = .rpcFailure(message: "permission denied")
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: request)
            Issue.record("A denied source read must fail")
        } catch { }
        client.forcedError = nil
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000010", memoryId: id,
            expectedHeads: ["00000000-0000-4000-8000-000000000004"]))
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: request)
            Issue.record("A forgotten memory must not expose its source")
        } catch { }
    }
}
