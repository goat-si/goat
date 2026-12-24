import Foundation

/// The colour of each provider account, kept on this phone because the host has no field for it.
///
/// A colour the host sends wins, then the one the person chose, then one assigned to an added account. The assigned one is
/// saved, so adding or switching off another account never changes it. The built-in account has no colour until one is chosen.
public final class ProviderAccentStore: @unchecked Sendable {
    struct Account: Equatable, Sendable {
        let instanceID: String
        let driver: String
        var hostAccent: String?
    }

    public static let shared = ProviderAccentStore()
    static let chosenKey = "goat.provider.accent.chosen"
    static let assignedKey = "goat.provider.accent.assigned"

    private let lock = NSLock()
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    private static func key(_ environmentID: String, _ instanceID: String) -> String { "\(environmentID)\u{1F}\(instanceID)" }

    private func read(_ storageKey: String) -> [String: String] {
        (defaults.dictionary(forKey: storageKey) as? [String: String]) ?? [:]
    }

    /// Colours by instance id. Pass every account of the machine, switched-off ones too, so two never share a colour by accident.
    func accents(environmentID: String, accounts: [Account]) -> [String: String] {
        lock.withLock {
            let chosen = read(Self.chosenKey)
            var assigned = read(Self.assignedKey), result: [String: String] = [:], missing: [Account] = []
            for account in accounts {
                let key = Self.key(environmentID, account.instanceID)
                if let known = ProviderAccentPalette.normalized(account.hostAccent) ?? ProviderAccentPalette.normalized(chosen[key]) {
                    result[account.instanceID] = known
                } else if ProviderAccountIdentity.isExtraAccount(instanceID: account.instanceID, driver: account.driver) {
                    if let saved = ProviderAccentPalette.normalized(assigned[key]) { result[account.instanceID] = saved } else { missing.append(account) }
                }
            }
            guard !missing.isEmpty else { return result }
            for account in missing.sorted(by: { $0.instanceID < $1.instanceID }) {
                let used = Set(accounts.filter { $0.driver == account.driver }.compactMap { result[$0.instanceID] })
                let swatches = ProviderAccentPalette.swatches, start = ProviderAccentPalette.startIndex(for: account.instanceID)
                let order = swatches.indices.map { swatches[(start + $0) % swatches.count].hexString }
                let accent = order.first { !used.contains($0) } ?? order[0]
                result[account.instanceID] = accent
                assigned[Self.key(environmentID, account.instanceID)] = accent
            }
            defaults.set(assigned, forKey: Self.assignedKey)
            return result
        }
    }

    /// Saves the person's choice; nil goes back to the assigned colour, or to none for the built-in account.
    func choose(_ accent: String?, environmentID: String, instanceID: String) {
        lock.withLock {
            var chosen = read(Self.chosenKey)
            chosen[Self.key(environmentID, instanceID)] = ProviderAccentPalette.normalized(accent)
            defaults.set(chosen, forKey: Self.chosenKey)
        }
    }

    /// Drops everything kept for a removed account, so a later account with the same id starts fresh.
    func forget(environmentID: String, instanceID: String) {
        lock.withLock {
            for storageKey in [Self.chosenKey, Self.assignedKey] {
                var values = read(storageKey)
                guard values.removeValue(forKey: Self.key(environmentID, instanceID)) != nil else { continue }
                defaults.set(values, forKey: storageKey)
            }
        }
    }
}
