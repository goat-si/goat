import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderEnvironmentStub: SettingsProviderEnvironmentServing {
    var environments: [String: SettingsProviderEnvironment]
    var requestedIDs: [String] = []
    init(_ environments: [String: SettingsProviderEnvironment]) { self.environments = environments }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        requestedIDs.append(environmentID)
        guard let value = environments[environmentID] else { throw GoatCoreError.rpcFailure(message: "offline") }
        return value
    }
}

@MainActor
@Suite("Provider accounts environments")
struct SettingsProviderAccountsPageModelTests {
    private func environment(_ id: String, allowed: Bool) -> SettingsProviderEnvironment {
        SettingsProviderEnvironment(id: id, label: id, canManageProviders: allowed, canMutateProviderInstance: allowed,
                                    canRefreshProviders: allowed, canRemoveAuthMethod: allowed,
                                    supportsProviderInstancePreconditions: true, providerInstances: [:], providers: [])
    }
    @Test func requestedEnvironmentIsIncludedAndShownFirstWithoutChangingScope() async {
        let client = ProviderEnvironmentStub(["a": environment("a", allowed: true), "b": environment("b", allowed: true)])
        let model = SettingsProviderAccountsPageModel(available: ["a", "b"], selected: ["a"], requested: "b", source: client)
        await model.load()
        #expect(model.environments.map(\.id) == ["b", "a"])
        #expect(Set(client.requestedIDs) == Set(["b", "a"]))
    }
    @Test func unknownRequestedMachineShowsMissingState() async {
        let client = ProviderEnvironmentStub([:])
        let model = SettingsProviderAccountsPageModel(available: [], selected: [], requested: "missing", source: client)
        await model.load()
        #expect(model.environmentMissing)
        #expect(model.environments.isEmpty)
        #expect(client.requestedIDs.isEmpty)
    }
    @Test func loadFailureIsVisibleInsteadOfAnEmptySuccess() async {
        let client = ProviderEnvironmentStub([:])
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: client)
        await model.load()
        #expect(model.errorMessage != nil)
    }
    @Test func limitedPermissionDoesNotShowProviderActions() async {
        let client = ProviderEnvironmentStub(["a": environment("a", allowed: false)])
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: client)
        await model.load()
        #expect(model.environments.first?.canManageProviders == false)
        #expect(model.canManage(environmentID: "a") == false)
    }

}
