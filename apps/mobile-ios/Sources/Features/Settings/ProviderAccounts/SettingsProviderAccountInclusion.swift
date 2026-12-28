import Foundation

/// RN CodexHomeRouteStatus.tsx:45-60 and CodexHomeRouteStatus.logic.test.ts:45-61.
enum SettingsProviderAccountInclusion {
    static func signsInHere(driver: String, installed: Bool, canAuthenticate: Bool?) -> Bool {
        canAuthenticate == true || (driver == "acpRegistry" && installed)
    }
    /// Providers that render status, setup copy, and refresh controls in `SettingsProviderAccountAuthView`,
    /// including Aside when `canAuthenticate == false` (matching Web `AccountSection.tsx` & Android parity).
    static func showsAuthDetails(driver: String, installed: Bool, canAuthenticate: Bool?) -> Bool {
        signsInHere(driver: driver, installed: installed, canAuthenticate: canAuthenticate) || driver == "aside"
    }
    static func supportsHome(driver: String) -> Bool {
        ["codex", "claudeAgent", "opencode", "pi"].contains(driver)
    }
    static func includes(driver: String, installed: Bool, canAuthenticate: Bool?) -> Bool {
        signsInHere(driver: driver, installed: installed, canAuthenticate: canAuthenticate) || supportsHome(driver: driver)
    }
    /// A new account's sign-in can open by itself. The computer lists the account before it has checked it ("unknown"), and a
    /// Claude folder that is signed in already must not start another flow.
    static func canOpenSignIn(_ provider: SettingsProviderAccount) -> Bool {
        provider.enabled && provider.installed && provider.canAuthenticate == true && provider.authStatus.lowercased() != "unknown"
    }
    /// Every account the person uses, also on a computer where the phone can only read them (`isAdded`, providers/view.ts).
    static func showsAccount(_ provider: SettingsProviderAccount) -> Bool {
        includes(driver: provider.driver, installed: provider.installed, canAuthenticate: provider.canAuthenticate)
            || (provider.driver == "aside" && (provider.installed || provider.enabled))
            || (ProviderAccountIdentity.supportsSeparateAccounts(provider.driver)
                && (provider.enabled || !ProviderAccountIdentity.isDefaultAccount(instanceID: provider.instanceID, driver: provider.driver)))
    }
}
