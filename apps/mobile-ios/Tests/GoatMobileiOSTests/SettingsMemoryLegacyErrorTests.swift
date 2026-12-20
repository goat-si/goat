import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy errors")
struct SettingsMemoryLegacyErrorTests {
    @Test func wireErrorRequiresKnownCodeAndCapacityDetails() throws {
        let valid = Data(#"{"_tag":"MemoryRpcError","code":"revision_changed"}"#.utf8)
        let error = try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: valid)
        #expect(error.code == .revisionChanged)
        let missingCapacity = Data(#"{"_tag":"MemoryRpcError","code":"capacity_exceeded"}"#.utf8)
        let unknown = Data(#"{"_tag":"MemoryRpcError","code":"unknown"}"#.utf8)
        let extra = Data(#"{"_tag":"MemoryRpcError","code":"revision_changed","cause":"private"}"#.utf8)
        let badDimension = Data(#"{"_tag":"MemoryRpcError","code":"capacity_exceeded","capacity":{"code":"capacity_exceeded","dimension":"unknown","current":1,"limit":2,"reclaimable":0}}"#.utf8)
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: missingCapacity) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: unknown) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: extra) }
        #expect(throws: DecodingError.self) { try JSONDecoder().decode(GoatCoreLegacyMemoryError.self, from: badDimension) }
    }
    @Test func previewPreservesRevisionAndForgetFailureCodes() async throws {
        let client = PreviewGoatCoreClient(legacyMemoryFixture: .threadEvidence)
        let environment = "synthetic-selected-tunnel"
        let space = "00000000-0000-4000-8000-000000000001"
        let id = "00000000-0000-4000-8000-000000000002"
        let stale = GoatCoreLegacyMemoryForgetInput(memorySpaceId: space, operationId: "00000000-0000-4000-8000-000000000010",
            memoryId: id, expectedHeads: ["00000000-0000-4000-8000-000000000099"])
        do {
            _ = try await client.forgetLegacyMemory(environmentID: environment, input: stale)
            Issue.record("A stale head must fail")
        } catch let error as GoatCoreLegacyMemoryError {
            #expect(error.code == .revisionChanged)
        }
        _ = try await client.forgetLegacyMemory(environmentID: environment, input: .init(memorySpaceId: space,
            operationId: "00000000-0000-4000-8000-000000000011", memoryId: id, expectedHeads: ["00000000-0000-4000-8000-000000000004"]))
        let source = GoatCoreLegacyMemoryReadSourceInput(memorySpaceId: space, memoryId: id, limit: 20,
            sourceThread: .init(environmentId: environment, threadId: "synthetic-source-thread"), messageIds: ["synthetic-message"])
        do {
            _ = try await client.readLegacyMemorySource(environmentID: environment, input: source)
            Issue.record("Forgotten source must fail")
        } catch let error as GoatCoreLegacyMemoryError {
            #expect(error.code == .forgotten)
        }
    }
}
