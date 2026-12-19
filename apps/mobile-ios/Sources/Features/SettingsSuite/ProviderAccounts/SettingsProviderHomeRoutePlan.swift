import Foundation

/// RN CodexHomeRouteStatus.tsx:113-150 (origin/goat2).
enum SettingsProviderHomeRoutePlan {
    enum Verdict: Equatable { case allowed, updateRequired, changed }
    static func canConfirm(
        opened: [String: SettingsProviderJSONValue]?, latest: [String: SettingsProviderJSONValue]?,
        supportsPreconditions: Bool
    ) -> Verdict {
        guard supportsPreconditions else { return .updateRequired }
        guard let opened, let latest else { return .changed }
        let keys = ["setupMode", "modelRoute", "opencodexBaseUrl", "opencodexAuth"]
        guard keys.allSatisfy({ opened[$0] == latest[$0] }) else { return .changed }
        return .allowed
    }
    static func applying(_ change: [String: SettingsProviderJSONValue], to config: [String: SettingsProviderJSONValue]) -> [String: SettingsProviderJSONValue] {
        config.merging(change) { _, new in new }
    }

    static func showHubDevices(usesHome: Bool, needsSetup: Bool, canOpen: Bool) -> Bool {
        usesHome && needsSetup && canOpen
    }

}
