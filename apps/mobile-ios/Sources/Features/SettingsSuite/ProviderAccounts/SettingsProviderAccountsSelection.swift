import Foundation

/// Handoff ordering and copy (apps/mobile/src/features/settings/provider-accounts-selection.ts:26-91, origin/goat2).
struct SettingsProviderSelectionCandidate: Equatable, Sendable {
    let instanceID: String
    let driver: String
    let authenticated: Bool
    let included: Bool
}

enum SettingsProviderAccountsSelection {
    static func select(
        _ providers: [SettingsProviderSelectionCandidate], driver: String?, instanceID: String?
    ) -> (accounts: [SettingsProviderSelectionCandidate], highlighted: SettingsProviderSelectionCandidate?) {
        let instance = instanceID.flatMap { id in id.isEmpty ? nil : providers.first { $0.instanceID == id } }
        let sameDriver = driver.map { name in name.isEmpty ? [] : providers.filter { $0.driver == name } } ?? []
        let highlighted = instance ?? sameDriver.first { !$0.authenticated } ?? sameDriver.first
        let included = providers.filter { $0.included || $0 == highlighted }
        guard let highlighted else { return (included, nil) }
        return ([highlighted] + included.filter { $0 != highlighted }, highlighted)
    }

    static func orderEnvironments(_ ids: [String], requested: String?) -> [String] {
        guard let requested, let index = ids.firstIndex(of: requested), index > 0 else { return ids }
        var result = ids
        result.remove(at: index)
        result.insert(requested, at: 0)
        return result
    }

    static func prompt(foundLabel: String?, requestedLabel: String?) -> String {
        if let foundLabel, !foundLabel.isEmpty { return "Set up \(foundLabel)." }
        if let requestedLabel, !requestedLabel.isEmpty {
            return "\(requestedLabel) isn't on this environment yet. Add it in web or desktop Settings, then sign in here."
        }
        return "The agent asked you to set up a provider on this environment."
    }
}
