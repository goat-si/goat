import Foundation
import Observation

/// Claude account edits and removal: apps/mobile/src/features/settings/ClaudeAccountControls.tsx:36-103, origin/goat2.
@Observable @MainActor
final class SettingsClaudeAccountControlsModel {
    private(set) var environment: SettingsProviderEnvironment
    let instanceID: String
    var name = ""
    var directory = ""
    private(set) var opened: SettingsProviderJSONValue?
    private(set) var removalConfirmationPresented = false
    private(set) var errorMessage: String?
    private(set) var pending = false
    private var removalSnapshot: SettingsProviderJSONValue?
    @ObservationIgnored private let source: any SettingsProviderConfigurationServing
    @ObservationIgnored private let onChange: @MainActor () async -> Void
    init(environment: SettingsProviderEnvironment, instanceID: String, source: any SettingsProviderConfigurationServing,
         onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.instanceID = instanceID; self.source = source; self.onChange = onChange
    }
    func updateEnvironment(_ value: SettingsProviderEnvironment) { environment = value }
    var instance: SettingsProviderJSONValue? { environment.providerInstances[instanceID] }
    var enabled: Bool { environment.canManageProviders && environment.canMutateProviderInstance && instance != nil && !pending }
    var canRemove: Bool { SettingsClaudeAccountPlan.canRemove(instanceID: instanceID) && enabled }
    func beginEditing() {
        guard enabled, let instance, case let .object(fields) = instance else { return }
        name = if case let .string(value)? = fields["displayName"] { value } else { "" }
        if case let .object(config)? = fields["config"], case let .string(value)? = config["homePath"] { directory = value }
        else { directory = "" }
        errorMessage = nil; opened = instance
    }
    func cancelEditing() { opened = nil }
    func requestRemoval() {
        guard canRemove, let instance else { return }
        removalSnapshot = instance; removalConfirmationPresented = true
    }
    func cancelRemoval() { removalConfirmationPresented = false; removalSnapshot = nil }
    func saveEdit() async { guard let opened else { return }; await save(opened, remove: false) }
    func confirmRemoval() async {
        guard removalConfirmationPresented, let snapshot = removalSnapshot else { return }
        removalConfirmationPresented = false; removalSnapshot = nil
        await save(snapshot, remove: true)
    }
    private func save(_ snapshot: SettingsProviderJSONValue, remove: Bool) async {
        guard !pending else { return }
        pending = true; errorMessage = nil
        defer { pending = false }
        do {
            let latest = try await source.load(environmentID: environment.id)
            guard latest.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard latest.canManageProviders, latest.canMutateProviderInstance else { return }
            guard let current = latest.providerInstances[instanceID], current == snapshot else {
                errorMessage = "This account changed. Reopen it and try again."; opened = nil; return
            }
            let mutation: SettingsProviderInstanceMutation
            if remove {
                guard SettingsClaudeAccountPlan.canRemove(instanceID: instanceID) else { return }
                mutation = .remove(instanceID: instanceID)
            } else {
                guard case var .object(fields) = current else { throw GoatCoreError.rpcFailure(message: "Invalid provider configuration") }
                var config: [String: SettingsProviderJSONValue] = if case let .object(value)? = fields["config"] { value } else { [:] }
                let folder = directory.trimmingCharacters(in: .whitespacesAndNewlines)
                if folder.isEmpty { config.removeValue(forKey: "homePath") } else { config["homePath"] = .string(folder) }
                fields["config"] = .object(config)
                let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
                if label.isEmpty { fields.removeValue(forKey: "displayName") } else { fields["displayName"] = .string(label) }
                mutation = .upsert(instanceID: instanceID, instance: .object(fields), expectedInstance: latest.supportsProviderInstancePreconditions ? current : nil)
            }
            let saved = try await source.mutate(environmentID: environment.id, mutation: mutation)
            guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            opened = nil; await onChange()
        } catch { errorMessage = SettingsProviderErrorText.message(error, fallback: "Could not update the Claude account.") }
    }
}

/// apps/mobile/src/features/settings/AddClaudeAccount.tsx:18-75, origin/goat2.
@Observable @MainActor
final class SettingsAddClaudeAccountModel {
    private(set) var environment: SettingsProviderEnvironment
    var adding = false
    var name = ""
    var directory = ""
    private(set) var errorMessage: String?
    private(set) var pending = false
    @ObservationIgnored private let source: any SettingsProviderConfigurationServing
    @ObservationIgnored private let onChange: @MainActor () async -> Void
    init(environment: SettingsProviderEnvironment, source: any SettingsProviderConfigurationServing,
         onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.source = source; self.onChange = onChange
    }
    func updateEnvironment(_ value: SettingsProviderEnvironment) { environment = value }
    var enabled: Bool { environment.canManageProviders && environment.canMutateProviderInstance && !pending }
    func save() async {
        guard enabled else { return }
        pending = true; errorMessage = nil
        defer { pending = false }
        do {
            let latest = try await source.load(environmentID: environment.id)
            guard latest.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard latest.canManageProviders, latest.canMutateProviderInstance else { return }
            switch SettingsClaudeAccountPlan.create(name: name, directory: directory, existingIDs: Set(latest.providerInstances.keys)) {
            case .failure(.nameRequired): errorMessage = "Enter a name for this account."
            case .failure(.directoryRequired): errorMessage = "Enter the Claude config folder this account is signed in with."
            case let .success(id, name, directory):
                let instance: SettingsProviderJSONValue = .object(["driver": .string("claudeAgent"), "enabled": .bool(true),
                    "displayName": .string(name), "config": .object(["homePath": .string(directory)])])
                let saved = try await source.mutate(environmentID: environment.id, mutation: .create(instanceID: id, instance: instance))
                guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
                adding = false; self.name = ""; self.directory = ""; await onChange()
            }
        } catch { errorMessage = SettingsProviderErrorText.message(error, fallback: "Could not add the Claude account.") }
    }
}
