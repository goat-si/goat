import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderConfigSpy: SettingsProviderConfigurationServing {
    var environment: SettingsProviderEnvironment
    var mutations: [SettingsProviderInstanceMutation] = []
    var fails = false
    init(_ environment: SettingsProviderEnvironment) { self.environment = environment }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment { environment }
    func mutate(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        if fails { throw GoatCoreError.rpcFailure(message: "denied") }
        mutations.append(mutation); return environment
    }
    func refresh(environmentID: String, instanceID: String) async throws -> SettingsProviderEnvironment { environment }
}

@MainActor
@Suite("Provider configuration actions")
struct SettingsProviderConfigurationActionsTests {
    private func environment(_ instance: SettingsProviderJSONValue, preconditions: Bool = true, writable: Bool = true) -> SettingsProviderEnvironment {
        .init(id: "studio", label: "Studio", canManageProviders: writable, canMutateProviderInstance: writable,
              canRefreshProviders: writable, canRemoveAuthMethod: writable, supportsProviderInstancePreconditions: preconditions,
              providerInstances: ["claude_work": instance], providers: [])
    }
    private var instance: SettingsProviderJSONValue { .object(["driver": .string("claudeAgent"), "displayName": .string("Work"), "config": .object(["homePath": .string("/old"), "other": .number(42)])]) }
    @Test func claudeEditKeepsUnchangedFieldsAndUsesPrecondition() async {
        let client = ProviderConfigSpy(environment(instance))
        let model = SettingsClaudeAccountControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.beginEditing(); model.directory = " /new "
        await model.saveEdit()
        #expect(client.mutations.count == 1)
        guard case let .upsert(id, updated, expected)? = client.mutations.first else { Issue.record("Expected upsert"); return }
        #expect(id == "claude_work")
        #expect(expected == instance)
        guard case let .object(fields) = updated, case let .object(config)? = fields["config"] else { Issue.record("Missing config"); return }
        #expect(config["homePath"] == .string("/new"))
        #expect(config["other"] == .number(42))
    }
    @Test func claudeEditRefusesAStaleSnapshot() async {
        let client = ProviderConfigSpy(environment(instance))
        let model = SettingsClaudeAccountControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.beginEditing()
        client.environment = environment(.object(["driver": .string("claudeAgent"), "displayName": .string("Changed")]))
        await model.saveEdit()
        #expect(client.mutations.isEmpty)
        #expect(model.errorMessage == "This account changed. Reopen it and try again.")
    }
    @Test func removalNeedsConfirmationAndDefaultCannotBeRemoved() async {
        let client = ProviderConfigSpy(environment(instance))
        let model = SettingsClaudeAccountControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.requestRemoval()
        #expect(model.removalConfirmationPresented)
        #expect(client.mutations.isEmpty)
        model.cancelRemoval(); await model.confirmRemoval()
        #expect(client.mutations.isEmpty)
        model.requestRemoval(); await model.confirmRemoval()
        #expect(client.mutations.count == 1)
        let defaultModel = SettingsClaudeAccountControlsModel(environment: client.environment, instanceID: "claudeAgent", source: client, onChange: {})
        defaultModel.requestRemoval()
        #expect(!defaultModel.removalConfirmationPresented)
    }
    @Test func homeChangeRefusesHostsWithoutPreconditions() async {
        let client = ProviderConfigSpy(environment(instance, preconditions: false))
        let model = SettingsProviderHomeControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.captureForChange()
        await model.change(["modelRoute": .string("opencodex")])
        #expect(client.mutations.isEmpty)
        #expect(model.errorMessage == "Update GOAT on this machine to change Home authentication.")
    }
    @Test func deniedHostErrorIsVisible() async {
        let client = ProviderConfigSpy(environment(instance)); client.fails = true
        let model = SettingsClaudeAccountControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.beginEditing(); await model.saveEdit()
        #expect(model.errorMessage != nil)
    }
    @Test func addValidatesBeforeCallingMutation() async {
        let client = ProviderConfigSpy(environment(instance))
        let model = SettingsAddClaudeAccountModel(environment: client.environment, source: client, onChange: {})
        model.directory = "/work"
        await model.save()
        #expect(client.mutations.isEmpty)
        #expect(model.errorMessage == "Enter a name for this account.")
        model.name = "Work"
        await model.save()
        guard case let .create(id, instance)? = client.mutations.first else { Issue.record("Expected create"); return }
        #expect(id == "claudeAgent_work")
        guard case let .object(fields) = instance else { Issue.record("Expected instance"); return }
        #expect(fields["displayName"] == .string("Work"))
    }

    @Test func homeChangePreservesUnrelatedFieldsAndTargetsTheInstance() async {
        let client = ProviderConfigSpy(environment(instance))
        let model = SettingsProviderHomeControlsModel(environment: client.environment, instanceID: "claude_work", source: client, onChange: {})
        model.captureForChange()
        await model.change(["modelRoute": .string("opencodex")])
        guard case let .upsert(id, updated, expected)? = client.mutations.first else { Issue.record("Expected route update"); return }
        #expect(id == "claude_work")
        #expect(expected == instance)
        guard case let .object(fields) = updated, case let .object(config)? = fields["config"] else { Issue.record("Missing config"); return }
        #expect(config["other"] == .number(42))
        #expect(config["modelRoute"] == .string("opencodex"))
    }

}
