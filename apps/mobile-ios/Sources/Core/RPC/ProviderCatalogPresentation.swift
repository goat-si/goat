import Foundation

/// One account of the providers frame, switched-off ones included.
struct ProviderCatalogAccount: Equatable, Sendable {
    let instanceID: String
    let driver: String
    let hostAccent: String?
    let isReady: Bool

    static func list(from providers: [[String: Any]]) -> [ProviderCatalogAccount] {
        var seen = Set<String>()
        return providers.compactMap { entry in
            guard let instanceID = LiveHostCatalogStore.nonEmpty(entry["instanceId"]) ?? LiveHostCatalogStore.nonEmpty(entry["driver"]),
                  seen.insert(instanceID).inserted else { return nil }
            return ProviderCatalogAccount(
                instanceID: instanceID, driver: LiveHostCatalogStore.nonEmpty(entry["driver"]) ?? instanceID,
                hostAccent: ProviderAccentPalette.normalized(entry["accentColor"] as? String),
                isReady: (entry["enabled"] as? Bool) ?? true && ComposerProviderAvailability(entry: entry) == .ready
            )
        }
    }
}

/// The order and the pauses a person set for their accounts on the PC (`readAccountSettings`, apps/web/src/providers/accountView.ts).
/// The host leaves a setting out while it is at its default.
struct ProviderAccountSettings: Equatable, Sendable {
    var providerOrder: [String] = []
    var accountOrder: [String: [String]] = [:]
    var defaults: [String: String] = [:]
    var paused: [String: [String]] = [:]

    init() {}
    init(settings: [String: Any]) {
        providerOrder = (settings["providerOrder"] as? [String]) ?? []
        accountOrder = (settings["providerAccountOrder"] as? [String: [String]]) ?? [:]
        defaults = (settings["driverDefaultAccounts"] as? [String: String]) ?? [:]
        paused = (settings["pausedAccounts"] as? [String: [String]]) ?? [:]
    }

    func isPaused(_ account: ProviderCatalogAccount) -> Bool { paused[account.driver]?.contains(account.instanceID) == true }
}

/// What the picker shows about an account besides its models. The catalog keeps the host's order, because the first model
/// decides what a new task starts on; the picker sorts by `providerSortIndex`.
enum ProviderCatalogPresentation {
    /// Drivers with an account that can run first, in the person's order, else the host's. Accounts of one driver stay together:
    /// the chosen default first, then the person's order, then the built-in account.
    static func sortIndexes(accounts: [ProviderCatalogAccount], settings: ProviderAccountSettings) -> [String: Int] {
        func position(_ id: String, in order: [String]?) -> Int { order?.firstIndex(of: id) ?? Int.max }
        struct Group { var key: String; var isReady: Bool; var position: Int; var host: Int; var members: [(account: ProviderCatalogAccount, host: Int)] }
        var groups: [Group] = []
        for (host, account) in accounts.enumerated() {
            let key = account.driver == ProviderAccountIdentity.registryDriver ? account.instanceID : account.driver
            let placed = position(account.instanceID, in: settings.providerOrder)
            if let index = groups.firstIndex(where: { $0.key == key }) {
                groups[index].isReady = groups[index].isReady || account.isReady
                groups[index].position = min(groups[index].position, placed)
                groups[index].members.append((account, host))
            } else {
                groups.append(Group(key: key, isReady: account.isReady, position: placed, host: host, members: [(account, host)]))
            }
        }
        groups.sort { ($0.isReady ? 0 : 1, $0.position, $0.host) < ($1.isReady ? 0 : 1, $1.position, $1.host) }
        var result: [String: Int] = [:]
        for group in groups {
            func rank(_ member: (account: ProviderCatalogAccount, host: Int)) -> (Int, Int, Int, Int, Int) {
                let id = member.account.instanceID, driver = member.account.driver
                return (settings.defaults[driver] == id ? 0 : 1, position(id, in: settings.accountOrder[driver]),
                        position(id, in: settings.providerOrder),
                        ProviderAccountIdentity.isDefaultAccount(instanceID: id, driver: driver) ? 0 : 1, member.host)
            }
            for member in group.members.sorted(by: { rank($0) < rank($1) }) { result[member.account.instanceID] = result.count }
        }
        return result
    }

    static func apply(to models: [ComposerModelOption], accounts: [ProviderCatalogAccount], settings: ProviderAccountSettings,
                      accents: [String: String]) -> [ComposerModelOption] {
        let indexes = sortIndexes(accounts: accounts, settings: settings)
        let paused = Set(accounts.filter(settings.isPaused).map(\.instanceID))
        return models.map { model in
            guard let id = model.providerInstanceID else { return model }
            var next = model
            next.providerAccentColor = accents[id]
            next.providerSortIndex = indexes[id]
            next.isProviderPaused = paused.contains(id)
            return next
        }
    }
}
