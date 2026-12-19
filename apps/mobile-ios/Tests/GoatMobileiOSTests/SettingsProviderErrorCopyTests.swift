import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Provider account error copy")
struct SettingsProviderErrorCopyTests {
    @Test func unattachedClientShowsActionableUserCopy() async {
        let model = SettingsProviderAccountsPageModel(available: ["machine"], selected: ["machine"], requested: nil,
            source: SettingsProviderEnvironmentClient(client: UnconfiguredGoatCoreClient()))
        await model.load()
        #expect(model.errorMessage == "Could not load provider accounts.")
    }
}
