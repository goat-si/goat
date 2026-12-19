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

    /// CodexHomeRouteStatus.tsx:95-111,234-250: report when a server clears a reference after saving.
    static func referenceCleared(before: SettingsProviderJSONValue, after: SettingsProviderJSONValue?) -> Bool {
        guard case let .object(previous) = before, case let .object(next)? = after else { return false }
        if case let .array(entries)? = previous["environment"] {
            let later: [SettingsProviderJSONValue] = if case let .array(value)? = next["environment"] { value } else { [] }
            for entry in entries {
                guard case let .object(fields) = entry, fields["secret"] != nil, let name = fields["name"] else { continue }
                let match = later.first { if case let .object(value) = $0 { return value["name"] == name }; return false }
                if case let .object(value)? = match, value["secret"] != nil { continue }
                return true
            }
        }
        guard case let .object(oldConfig)? = previous["config"] else { return false }
        let newConfig: [String: SettingsProviderJSONValue] = if case let .object(value)? = next["config"] { value } else { [:] }
        return oldConfig.contains { key, value in isSecretReference(value) && !isSecretReference(newConfig[key]) }
    }
    private static func isSecretReference(_ value: SettingsProviderJSONValue?) -> Bool {
        guard case let .object(fields)? = value, case let .string(provider)? = fields["provider"],
              case let .string(reference)? = fields["reference"], !provider.isEmpty, provider.count <= 64,
              !reference.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, reference.count <= 1_024,
              !reference.contains("\n"), !reference.contains("\r") else { return false }
        return provider.range(of: "^[a-zA-Z0-9][a-zA-Z0-9_-]*$", options: .regularExpression) != nil
    }
}
