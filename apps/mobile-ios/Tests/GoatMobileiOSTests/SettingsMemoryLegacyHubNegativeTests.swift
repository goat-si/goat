import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory hub installation negatives")
struct SettingsMemoryLegacyHubNegativeTests {
    @Test func malformedCredentialCannotInstallOrLeak() async throws {
        let client = PreviewGoatCoreClient()
        let secret = String(repeating: "z", count: 42)
        let update = GoatCoreLegacyMemoryHubUpdateInput(requestId: "00000000-0000-4000-8000-000000000091", expectedVersion: 1,
            action: .installCredential(hubEnvironmentId: "synthetic-selected-tunnel", endpoint: "https://hub.example.test",
                memorySpaceId: "00000000-0000-4000-8000-000000000001", credential: secret))
        #expect(!String(reflecting: update).contains(secret))
        #expect(throws: EncodingError.self) { try JSONEncoder().encode(update) }
        do {
            _ = try await client.updateLegacyMemoryHubSettings(environmentID: "synthetic-device", input: update)
            Issue.record("A malformed credential must not install")
        } catch let error as GoatCoreLegacyMemoryError {
            #expect(error.code == .invalidOutput)
            #expect(!String(reflecting: error).contains(secret))
        }
        let state = try await client.loadLegacyMemoryHubSettings(environmentID: "synthetic-device")
        #expect(state.settings == .disabled && state.version == 1)
    }
}

@Suite("Settings Memory unconfigured sharing")
struct SettingsMemoryLegacyHubBindingTests {
    @Test func productionDefaultReportsMissingBinding() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        do {
            _ = try await client.loadLegacyMemoryHubSettings(environmentID: "synthetic-selected-tunnel")
            Issue.record("Expected missing binding")
        } catch let error as GoatCoreError {
            #expect(error == .coreBindingNotAttached(operation: "loadLegacyMemoryHubSettings"))
        } catch { Issue.record("Unexpected error") }
    }
}
