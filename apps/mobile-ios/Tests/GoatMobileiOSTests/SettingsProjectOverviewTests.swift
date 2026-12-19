import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings project overview")
struct SettingsProjectOverviewTests {
    @Test func onlyCapableClientsRegisterTheOverviewRoute() {
        func pages(_ client: any GoatCoreClientProtocol) -> SettingsPageDestinations {
            .live(SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                                      identity: .preview, machines: { [] }))
        }
        #expect(pages(PreviewGoatCoreClient()).canOpen(.settingsProjectOverview))
        #expect(!pages(UnconfiguredGoatCoreClient()).canOpen(.settingsProjectOverview))
    }

    @Test func capabilityIsExplicitAndPreviewCanServeOverview() {
        #expect(PreviewGoatCoreClient().canLoadProjectOverview)
        #expect(!UnconfiguredGoatCoreClient().canLoadProjectOverview)
    }
}
