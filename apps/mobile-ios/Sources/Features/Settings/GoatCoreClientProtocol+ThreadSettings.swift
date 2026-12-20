import Foundation

/// Unattached clients fail honestly; Settings > Threads then shows no computer sections, as RN does without a
/// reference target (SettingsThreadsRouteScreen.tsx:93-95).
public extension GoatCoreClientProtocol {
    func loadThreadServerSettings(environmentID: String) async throws -> SettingsThreadServerSettings {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadServerSettings")
    }
    func updateThreadServerSettings(environmentID: String, patch: SettingsThreadServerSettingsPatch) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateThreadServerSettings")
    }
}
