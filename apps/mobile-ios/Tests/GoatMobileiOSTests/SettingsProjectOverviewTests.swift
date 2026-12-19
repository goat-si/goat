import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings project overview")
struct SettingsProjectOverviewTests {
    @Test func capabilityIsExplicitAndPreviewCanServeOverview() {
        #expect(PreviewGoatCoreClient().canLoadProjectOverview)
        #expect(!UnconfiguredGoatCoreClient().canLoadProjectOverview)
    }
}
