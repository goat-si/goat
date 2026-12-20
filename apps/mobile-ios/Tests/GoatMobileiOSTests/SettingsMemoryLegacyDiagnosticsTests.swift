import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory legacy sync diagnostics")
struct SettingsMemoryLegacyDiagnosticsTests {
    @Test func previewReconcileUsesVersionAndDoesNotClaimSynchronization() async throws {
        let client = PreviewGoatCoreClient()
        let environment = "synthetic-selected-tunnel"
        let diagnostics = try await client.loadLegacyMemoryHubDiagnostics(environmentID: environment)
        #expect(diagnostics.version == 7 && diagnostics.connection == "unreachable")
        let request = GoatCoreLegacyMemoryHubReconcileInput(memorySpaceId: "00000000-0000-4000-8000-000000000001",
            environmentId: environment, expectedVersion: diagnostics.version)
        let result = try await client.reconcileLegacyMemoryHub(environmentID: environment, input: request)
        #expect(result.version == 7 && result.rearmedClasses == ["availability"])
        let after = try await client.loadLegacyMemoryHubDiagnostics(environmentID: environment)
        #expect(after.connection == "unreachable")
        let stale = GoatCoreLegacyMemoryHubReconcileInput(memorySpaceId: request.memorySpaceId,
            environmentId: environment, expectedVersion: 6)
        do {
            _ = try await client.reconcileLegacyMemoryHub(environmentID: environment, input: stale)
            Issue.record("A stale diagnostic version must fail")
        } catch { }
    }
}
