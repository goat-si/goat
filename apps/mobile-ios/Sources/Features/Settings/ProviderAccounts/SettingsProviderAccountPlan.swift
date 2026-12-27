import Foundation

/// Ids and rules for adding and removing an account of any provider with separate sign-ins
/// (`deriveInstanceId` and `deriveAvailableInstanceId`, packages/goat2-client provider-instance-ids).
enum SettingsProviderAccountPlan {
    /// "codex_work", then "codex_work_2". A name without latin letters or digits gives "codex_2". The host refuses ids that differ
    /// only in case, so they are compared without it.
    static func instanceID(driver: String, name: String, existingIDs: Set<String>) -> String {
        let slug = name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            .replacingOccurrences(of: "[^a-z0-9]+", with: "_", options: .regularExpression)
            .trimmingCharacters(in: CharacterSet(charactersIn: "_"))
            .prefix(48)
        let base = slug.isEmpty ? driver : "\(driver)_\(slug)"
        let occupied = Set(existingIDs.map { $0.lowercased() }).union([driver.lowercased()])
        var id = base
        var suffix = 2
        while occupied.contains(id.lowercased()) {
            let tail = "_\(suffix)"
            id = String(base.prefix(64 - tail.count)) + tail
            suffix += 1
        }
        return id
    }

    /// Only an added account of the five drivers can go; the driver's built-in account always stays.
    static func canRemove(instanceID: String, driver: String) -> Bool {
        ProviderAccountIdentity.supportsSeparateAccounts(driver)
            && !ProviderAccountIdentity.isDefaultAccount(instanceID: instanceID, driver: driver)
    }

    /// The drivers this computer knows, in the usual order; all of them when it reports none.
    static func drivers(in environment: SettingsProviderEnvironment) -> [String] {
        let reported = Set(environment.providers.map(\.driver))
        let known = ProviderAccountIdentity.separateAccountDrivers.filter(reported.contains)
        return known.isEmpty ? ProviderAccountIdentity.separateAccountDrivers : known
    }

    /// Every id in use, whichever list the host names it in.
    static func occupiedIDs(in environment: SettingsProviderEnvironment) -> Set<String> {
        Set(environment.providerInstances.keys).union(environment.providers.map(\.instanceID))
    }
}
