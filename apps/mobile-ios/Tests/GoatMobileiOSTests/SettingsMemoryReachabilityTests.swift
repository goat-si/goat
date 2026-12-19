import Testing
@testable import GoatMobileiOSCore

// RN memoryReachability.logic.ts:15-31: GOAT 2 requires both its Pen route and host_memory.
@Suite("Settings Memory reachability")
struct SettingsMemoryReachabilityTests {
    @Test func previewProvidesFixtureReachability() async throws {
        let client: any GoatCoreClientProtocol = PreviewGoatCoreClient()
        let availability = try await client.loadMemoryReachability()
        #expect(availability["synthetic-selected-tunnel"] == true)
        #expect(availability["unknown"] == nil)
    }
    @Test func unconfiguredClientReportsMissingReachabilityBinding() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        do {
            _ = try await client.loadMemoryReachability()
            Issue.record("Expected a missing binding error")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "loadMemoryReachability"))
        } catch {
            Issue.record("Unexpected error: \(error)")
        }
    }
    @Test func goat2RequiresTheHostMemoryPhoneCapability() {
        #expect(SettingsMemoryReachability.isGoat2Available(isGoat2Pen: true, phoneCapabilities: ["host_memory"]))
        #expect(!SettingsMemoryReachability.isGoat2Available(isGoat2Pen: true, phoneCapabilities: []))
        #expect(!SettingsMemoryReachability.isGoat2Available(isGoat2Pen: false, phoneCapabilities: ["host_memory"]))
    }

    @Test func legacyProtocolAndGoat2AreIndependentWaysToReachMemory() {
        #expect(SettingsMemoryReachability.isReachable(legacyMemorySupported: true, isGoat2Pen: false, phoneCapabilities: []))
        #expect(SettingsMemoryReachability.isReachable(legacyMemorySupported: false, isGoat2Pen: true, phoneCapabilities: ["host_memory"]))
        #expect(!SettingsMemoryReachability.isReachable(legacyMemorySupported: false, isGoat2Pen: false, phoneCapabilities: []))
    }
}
