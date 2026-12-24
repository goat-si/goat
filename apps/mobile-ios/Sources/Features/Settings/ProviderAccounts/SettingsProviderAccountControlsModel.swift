import Foundation
import Observation

typealias SettingsClaudeAccountControlsModel = SettingsProviderAccountControlsModel
typealias SettingsAddClaudeAccountModel = SettingsAddProviderAccountModel

/// Editing and removing one account: its name, its colour, and the config folder of a Claude account
/// (ProviderInstanceCard.tsx; first ported from ClaudeAccountControls.tsx).
@Observable @MainActor
final class SettingsProviderAccountControlsModel {
    private(set) var environment: SettingsProviderEnvironment
    let instanceID: String
    var name = ""
    var directory = ""
    var accentColor: String?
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
    var provider: SettingsProviderAccount? { environment.providers.first { $0.instanceID == instanceID } }
    var driver: String { Self.string("driver", in: instance) ?? provider?.driver ?? instanceID }
    var hasConfigFolder: Bool { driver == "claudeAgent" }
    /// The computer keeps a folder for this account but never says which, so an empty field must not read as "none".
    var keepsHiddenFolder: Bool { directory.isEmpty && provider?.configuredKeys.contains("homePath") == true }
    var enabled: Bool { environment.canManageProviders && environment.canMutateProviderInstance && instance != nil && !pending }
    var canRemove: Bool { SettingsProviderAccountPlan.canRemove(instanceID: instanceID, driver: driver) && enabled }

    private static func string(_ key: String, in value: SettingsProviderJSONValue?) -> String? {
        guard case let .object(fields)? = value, case let .string(text)? = fields[key] else { return nil }
        return text
    }

    func beginEditing() {
        guard enabled, let instance, case let .object(fields) = instance else { return }
        name = Self.string("displayName", in: instance) ?? ""
        directory = Self.string("homePath", in: fields["config"]) ?? ""
        accentColor = provider?.accentColor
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
                guard SettingsProviderAccountPlan.canRemove(instanceID: instanceID, driver: driver) else { return }
                mutation = .remove(instanceID: instanceID)
            } else {
                guard case var .object(fields) = current else { throw GoatCoreError.rpcFailure(message: "Invalid provider configuration") }
                if hasConfigFolder {
                    var config: [String: SettingsProviderJSONValue] = if case let .object(value)? = fields["config"] { value } else { [:] }
                    let folder = directory.trimmingCharacters(in: .whitespacesAndNewlines)
                    if folder.isEmpty { config.removeValue(forKey: "homePath") } else { config["homePath"] = .string(folder) }
                    fields["config"] = .object(config)
                }
                let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
                if label.isEmpty { fields.removeValue(forKey: "displayName") } else { fields["displayName"] = .string(label) }
                mutation = .upsert(instanceID: instanceID, instance: .object(fields), expectedInstance: latest.supportsProviderInstancePreconditions ? current : nil)
            }
            let saved = try await source.mutate(environmentID: environment.id, mutation: mutation)
            guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            if !remove, accentColor != latest.providers.first(where: { $0.instanceID == instanceID })?.accentColor {
                try await source.setAccent(environmentID: environment.id, instanceID: instanceID, accentColor: accentColor)
            }
            opened = nil; await onChange()
        } catch {
            errorMessage = SettingsProviderErrorText.message(error, fallback: hasConfigFolder ? "Could not update the Claude account." : "Could not update the account.")
        }
    }
}

/// Adding another account of a provider (AddProviderInstanceDialog.tsx; first ported from AddClaudeAccount.tsx).
@Observable @MainActor
final class SettingsAddProviderAccountModel {
    private(set) var environment: SettingsProviderEnvironment
    var adding = false
    var driver: String
    var name = ""
    var directory = ""
    var accentColor: String?
    private(set) var errorMessage: String?
    private(set) var pending = false
    @ObservationIgnored private let source: any SettingsProviderConfigurationServing
    @ObservationIgnored private let onCreated: @MainActor (String) -> Void
    @ObservationIgnored private let onChange: @MainActor () async -> Void
    init(environment: SettingsProviderEnvironment, driver: String = "claudeAgent", source: any SettingsProviderConfigurationServing,
         onCreated: @escaping @MainActor (String) -> Void = { _ in }, onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.driver = driver; self.source = source; self.onCreated = onCreated; self.onChange = onChange
    }
    func updateEnvironment(_ value: SettingsProviderEnvironment) { environment = value }
    var drivers: [String] { SettingsProviderAccountPlan.drivers(in: environment) }
    var hasConfigFolder: Bool { driver == "claudeAgent" }
    var enabled: Bool { environment.canManageProviders && environment.canMutateProviderInstance && !pending }
    func cancel() { adding = false; errorMessage = nil }

    func save() async {
        guard enabled else { return }
        pending = true; errorMessage = nil
        defer { pending = false }
        do {
            let latest = try await source.load(environmentID: environment.id)
            guard latest.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard latest.canManageProviders, latest.canMutateProviderInstance, ProviderAccountIdentity.supportsSeparateAccounts(driver) else { return }
            let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !label.isEmpty else { errorMessage = "Enter a name for this account."; return }
            let id = SettingsProviderAccountPlan.instanceID(driver: driver, name: label, existingIDs: SettingsProviderAccountPlan.occupiedIDs(in: latest))
            var fields: [String: SettingsProviderJSONValue] = ["driver": .string(driver), "enabled": .bool(true), "displayName": .string(label)]
            let folder = directory.trimmingCharacters(in: .whitespacesAndNewlines)
            if hasConfigFolder, !folder.isEmpty { fields["config"] = .object(["homePath": .string(folder)]) }
            let saved = try await source.mutate(environmentID: environment.id, mutation: .create(instanceID: id, instance: .object(fields)))
            guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            // The account exists now, so a colour that could not be kept must not look like a failed add.
            if let accentColor { try? await source.setAccent(environmentID: environment.id, instanceID: id, accentColor: accentColor) }
            adding = false; name = ""; directory = ""; accentColor = nil
            await onChange()
            onCreated(id)
        } catch {
            errorMessage = SettingsProviderErrorText.message(error, fallback: hasConfigFolder ? "Could not add the Claude account." : "Could not add the account.")
        }
    }
}
