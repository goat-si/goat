import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private struct WrongProviderEnvironmentSource: SettingsProviderEnvironmentServing {
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        .init(id: "other", label: "Other", canManageProviders: true, canMutateProviderInstance: true,
              canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
              providerInstances: [:], providers: [])
    }
}

@MainActor
@Suite("Provider environment identity")
struct SettingsProviderEnvironmentIdentityTests {
    @Test func mismatchedHostResponseIsAnErrorAndIsNotDisplayed() async {
        let model = SettingsProviderAccountsPageModel(available: ["requested"], selected: ["requested"], requested: nil, source: WrongProviderEnvironmentSource())
        await model.load()
        #expect(model.environments.isEmpty)
        #expect(model.errorMessage != nil)
    }
}
