import Foundation
import Testing
@testable import GoatMobileiOSCore

/// CodexHomeRouteStatus.tsx:253-256 requests a fresh provider and model refresh.
@MainActor
@Suite("Provider refresh options")
struct SettingsProviderRefreshOptionsTests {
    @Test func previewReceivesFreshAndRefreshModelsFlags() async throws {
        let client = PreviewGoatCoreClient()
        let source = SettingsProviderConfigurationClient(client: client)
        _ = try await source.refresh(environmentID: "studio", instanceID: "codex")
        let last = client.providerAccounts.lock.withLock { client.providerAccounts.lastRefresh }
        #expect(last?.fresh == true)
        #expect(last?.refreshModels == true)
    }
}
