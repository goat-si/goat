import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory Preview device reachability")
struct SettingsMemoryPreviewDeviceReachabilityTests {
    @Test func bothSyntheticMemoryHostsAreReachable() async throws {
        let values = try await PreviewGoatCoreClient().loadMemoryReachability()
        #expect(values["synthetic-selected-tunnel"] == true)
        #expect(values["synthetic-device"] == true)
    }
}
