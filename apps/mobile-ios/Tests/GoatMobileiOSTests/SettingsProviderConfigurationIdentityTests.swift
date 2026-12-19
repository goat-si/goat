import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class WrongProviderConfigurationSource: SettingsProviderConfigurationServing {
    var writes = 0
    let instance: SettingsProviderJSONValue = .object(["driver": .string("claudeAgent"), "config": .object([:])])
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        .init(id: "other", label: "Other", canManageProviders: true, canMutateProviderInstance: true,
              canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
              providerInstances: ["work": instance], providers: [])
    }
    func mutate(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        writes += 1; return try await load(environmentID: environmentID)
    }
    func refresh(environmentID: String, instanceID: String) async throws -> SettingsProviderEnvironment { try await load(environmentID: environmentID) }
}

@MainActor
@Suite("Provider configuration response identity")
struct SettingsProviderConfigurationIdentityTests {
    @Test func mismatchedEnvironmentCannotDriveAnAccountMutation() async {
        let source = WrongProviderConfigurationSource()
        let environment = SettingsProviderEnvironment(id: "requested", label: "Requested", canManageProviders: true,
            canMutateProviderInstance: true, canRefreshProviders: true, canRemoveAuthMethod: true,
            supportsProviderInstancePreconditions: true, providerInstances: ["work": source.instance], providers: [])
        let model = SettingsClaudeAccountControlsModel(environment: environment, instanceID: "work", source: source, onChange: {})
        model.beginEditing(); await model.saveEdit()
        #expect(source.writes == 0)
        #expect(model.errorMessage != nil)
    }
    @Test func mismatchedEnvironmentCannotDriveHomeOrCreateMutations() async {
        let source = WrongProviderConfigurationSource()
        let environment = SettingsProviderEnvironment(id: "requested", label: "Requested", canManageProviders: true,
            canMutateProviderInstance: true, canRefreshProviders: true, canRemoveAuthMethod: true,
            supportsProviderInstancePreconditions: true, providerInstances: ["work": source.instance], providers: [])
        let home = SettingsProviderHomeControlsModel(environment: environment, instanceID: "work", source: source, onChange: {})
        home.captureForChange(); await home.change(["modelRoute": .string("opencodex")])
        let add = SettingsAddClaudeAccountModel(environment: environment, source: source, onChange: {})
        add.name = "Work"; add.directory = "/work"; await add.save()
        #expect(source.writes == 0)
        #expect(home.errorMessage != nil)
        #expect(add.errorMessage != nil)
    }

}
