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
    var accountName: String? { provider?.accountName }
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
                errorMessage = GoatL10n.sourceText("This account changed. Reopen it and try again."); opened = nil; return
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
            errorMessage = SettingsProviderErrorText.message(error, fallback: ProviderAccountL10n.text("Could not update the account.", "계정을 변경하지 못했습니다."))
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
    /// The account asked for when the answer got lost. The computer may have added it all the same.
    private var unconfirmed: (id: String, driver: String, name: String?, folder: String, requestID: String)?
    /// Ids other devices took first that one add goes past.
    private static let maxTakenIDs = 16
    private static let openOutcomes: Set<String> = ["unknown_outcome", "outcome_unknown", "peer_unreachable", "remote_unreachable"]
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
    func cancel() { adding = false; errorMessage = nil; unconfirmed = nil }

    func save() async {
        guard enabled else { return }
        pending = true; errorMessage = nil
        defer { pending = false }
        do {
            let latest = try await source.load(environmentID: environment.id)
            guard latest.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard latest.canManageProviders, latest.canMutateProviderInstance, ProviderAccountIdentity.supportsSeparateAccounts(driver) else { return }
            let trimmedLabel = name.trimmingCharacters(in: .whitespacesAndNewlines)
            let label = trimmedLabel.isEmpty ? nil : trimmedLabel
            let folder = hasConfigFolder ? directory.trimmingCharacters(in: .whitespacesAndNewlines) : ""
            var occupied = SettingsProviderAccountPlan.occupiedIDs(in: latest)
            var request = unconfirmed.flatMap { earlier in
                earlier.driver == driver && earlier.name == label && earlier.folder == folder ? earlier : nil
            }
            if request == nil, let earlier = unconfirmed { occupied.insert(earlier.id) }
            var fields: [String: SettingsProviderJSONValue] = ["driver": .string(driver), "enabled": .bool(true)]
            if let label { fields["displayName"] = .string(label) }
            if !folder.isEmpty { fields["config"] = .object(["homePath": .string(folder)]) }
            var id = ""
            for attempt in 0..<Self.maxTakenIDs {
                let current = request ?? (SettingsProviderAccountPlan.instanceID(driver: driver, existingIDs: occupied), driver, label, folder, UUID().uuidString)
                unconfirmed = current
                do {
                    let saved = try await source.mutate(environmentID: environment.id,
                        mutation: .create(instanceID: current.id, instance: .object(fields), clientRequestID: current.requestID))
                    guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
                    id = current.id
                    break
                } catch let refusal as LiveStructuredRPCError {
                    // Not a refusal: whether the computer added it is not known, so the same request is asked again.
                    if Self.openOutcomes.contains(refusal.reason) { throw refusal }
                    unconfirmed = nil
                    guard refusal.reason == "instance_exists", attempt < Self.maxTakenIDs - 1 else { throw refusal }
                    occupied.insert(current.id)
                    request = nil
                }
            }
            unconfirmed = nil
            // The account exists now, so a colour that could not be kept must not look like a failed add.
            if let accentColor { try? await source.setAccent(environmentID: environment.id, instanceID: id, accentColor: accentColor) }
            adding = false; name = ""; directory = ""; accentColor = nil
            await onChange()
            onCreated(id)
        } catch {
            errorMessage = SettingsProviderErrorText.message(error, fallback: ProviderAccountL10n.text("Could not add the account.", "계정을 추가하지 못했습니다."))
        }
    }
}
