import Foundation

/// Ids and rules for adding and removing an account of any provider with separate sign-ins
/// (`deriveInstanceId` and `deriveAvailableInstanceId`, packages/goat2-client provider-instance-ids).
enum SettingsProviderAccountPlan {
    /// The next free stable slot for a provider's added account. The host compares ids without letter case.
    static func instanceID(driver: String, existingIDs: Set<String>) -> String {
        let occupied = Set(existingIDs.map { $0.lowercased() }).union([driver.lowercased()])
        var suffix = 2
        while occupied.contains("\(driver)-\(suffix)".lowercased()) {
            suffix += 1
        }
        return "\(driver)-\(suffix)"
    }

    /// Only an added account of the five drivers can go; the driver's built-in account always stays.
    static func canRemove(instanceID: String, driver: String) -> Bool {
        ProviderAccountIdentity.supportsSeparateAccounts(driver)
            && !ProviderAccountIdentity.isDefaultAccount(instanceID: instanceID, driver: driver)
    }

    /// What the removal alert asks. The name is the one the account has in the list, so two accounts never read the same.
    static func removalTitle(for provider: SettingsProviderAccount, locale: Locale) -> String {
        let name = SettingsProviderAccountsSelection.displayName(
            driver: provider.driver, instanceID: provider.instanceID, displayName: provider.displayName,
            accountName: provider.accountName, modelRoute: nil
        )
        return ProviderAccountL10n.text("Remove \(name)?", "\(name) 계정을 제거할까요?", locale: locale)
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
