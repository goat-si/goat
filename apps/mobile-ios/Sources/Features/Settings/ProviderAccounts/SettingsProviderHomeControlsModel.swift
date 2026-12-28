import Foundation
import Observation

/// apps/mobile/src/features/settings/CodexHomeRouteStatus.tsx:165-281: re-read state and enforce host preconditions before route writes.
@Observable @MainActor
final class SettingsProviderHomeControlsModel {
    private(set) var environment: SettingsProviderEnvironment
    let instanceID: String
    private(set) var pending = false
    private(set) var errorMessage: String?
    private(set) var notice: String?
    private var opened: SettingsProviderJSONValue?
    @ObservationIgnored private let source: any SettingsProviderConfigurationServing
    @ObservationIgnored private let onChange: @MainActor () async -> Void
    init(environment: SettingsProviderEnvironment, instanceID: String, source: any SettingsProviderConfigurationServing,
         onChange: @escaping @MainActor () async -> Void) {
        self.environment = environment; self.instanceID = instanceID; self.source = source; self.onChange = onChange
    }
    func updateEnvironment(_ value: SettingsProviderEnvironment) { environment = value }
    var instance: SettingsProviderJSONValue? { environment.providerInstances[instanceID] }
    var config: [String: SettingsProviderJSONValue]? { Self.config(instance) }
    var canManage: Bool { environment.canManageProviders && environment.canMutateProviderInstance }
    var canWrite: Bool { canManage && instance != nil && environment.supportsProviderInstancePreconditions && !pending }
    func captureForChange() { opened = instance }
    func change(_ patch: [String: SettingsProviderJSONValue]) async {
        guard !pending else { return }
        pending = true; errorMessage = nil; notice = nil
        defer { pending = false }
        do {
            let latest = try await source.load(environmentID: environment.id)
            guard latest.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            guard latest.canManageProviders, latest.canMutateProviderInstance else { return }
            let latestInstance = latest.providerInstances[instanceID]
            switch SettingsProviderHomeRoutePlan.canConfirm(opened: Self.config(opened), latest: Self.config(latestInstance), supportsPreconditions: latest.supportsProviderInstancePreconditions) {
            case .updateRequired: errorMessage = GoatL10n.sourceText("Update GOAT on this machine to change Home authentication."); return
            case .changed: errorMessage = GoatL10n.sourceText("Settings changed on another device. Review them and try again."); return
            case .allowed: break
            }
            guard let latestInstance, case var .object(fields) = latestInstance else { throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Settings changed on another device. Review them and try again.")) }
            fields["config"] = .object(SettingsProviderHomeRoutePlan.applying(patch, to: Self.config(latestInstance) ?? [:]))
            let proposed: SettingsProviderJSONValue = .object(fields)
            let saved = try await source.mutate(environmentID: environment.id,
                mutation: .upsert(instanceID: instanceID, instance: proposed, expectedInstance: latestInstance))
            guard saved.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            if SettingsProviderHomeRoutePlan.referenceCleared(before: proposed, after: saved.providerInstances[instanceID]) {
                let provider = environment.providers.first { $0.instanceID == instanceID }
                let name = provider.map {
                    SettingsProviderAccountsSelection.displayName(driver: $0.driver, instanceID: $0.instanceID,
                        displayName: $0.displayName, accountName: $0.accountName, modelRoute: $0.modelRoute)
                } ?? instanceID
                notice = GoatL10n.sourceText("The saved key for \(name) was cleared because its address changed. Re-enter it in Settings on desktop or web.")
            }
            let refreshed = try await source.refresh(environmentID: environment.id, instanceID: instanceID)
            guard refreshed.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            await onChange()
        } catch { errorMessage = SettingsProviderErrorText.homeMessage(error, fallback: GoatL10n.sourceText("Could not update OpenCodex Home settings.")) }
    }
    func refresh() async {
        guard !pending, environment.canRefreshProviders else { return }
        pending = true; errorMessage = nil; notice = nil
        defer { pending = false }
        do {
            let refreshed = try await source.refresh(environmentID: environment.id, instanceID: instanceID)
            guard refreshed.id == environment.id else { throw GoatCoreError.rpcFailure(message: "Provider response did not match this machine.") }
            await onChange()
        }
        catch { errorMessage = SettingsProviderErrorText.homeMessage(error, fallback: GoatL10n.sourceText("Could not check OpenCodex Home status.")) }
    }
    private static func config(_ instance: SettingsProviderJSONValue?) -> [String: SettingsProviderJSONValue]? {
        guard case let .object(fields)? = instance else { return nil }
        if case let .object(config)? = fields["config"] { return config }
        return [:]
    }
}
