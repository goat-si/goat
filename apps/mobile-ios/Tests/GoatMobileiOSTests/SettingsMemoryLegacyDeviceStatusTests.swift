import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory Preview device status")
struct SettingsMemoryLegacyDeviceStatusTests {
    @Test func unconfiguredDeviceReportsDisabledWithoutInventingRetainedMemory() async throws {
        let client = PreviewGoatCoreClient()
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: "synthetic-device", input: .init(includeRetainedLocalSpaceId: true))
        #expect(status.state == "disabled" && status.memorySpaceId == nil)
        #expect(status.retainedLocalSpaceIdPresent && status.retainedLocalSpaceId == nil)
    }
    @Test func stagedMemberReportsOfflineUntilItConnects() async throws {
        let client = PreviewGoatCoreClient()
        let space = "00000000-0000-4000-8000-000000000001"
        let install = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000079", expectedVersion: 1,
            action: .installCredential(hubEnvironmentId: "synthetic-selected-tunnel", endpoint: "https://hub.example.test",
                memorySpaceId: space, credential: String(repeating: "z", count: 43)))
        _ = try await client.updateLegacyMemoryHubSettings(environmentID: "synthetic-device", input: install)
        let status = try await client.loadLegacyMemorySyncStatus(environmentID: "synthetic-device", input: .init())
        #expect(status.state == "offline" && status.memorySpaceId == space)
    }
}
