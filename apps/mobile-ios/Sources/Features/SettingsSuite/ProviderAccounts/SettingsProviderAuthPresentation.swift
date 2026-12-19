import Foundation

/// RN SettingsProviderAccountsRouteScreen.tsx:253-260 (origin/goat2).
enum SettingsProviderAuthPresentation {
    static func isActive(_ phase: String?) -> Bool {
        phase == "starting" || phase == "waiting" || phase == "verifying"
    }
    static func isSignedIn(status: String, phase: String?) -> Bool {
        status == "authenticated" || (status == "unknown" && phase == "succeeded")
    }
    static func showsRemoveMethod(active: Bool, removable: Bool) -> Bool { !active && removable }
    static func removeMethodDisabled(disabled: Bool, canRemove: Bool) -> Bool { disabled || !canRemove }

}
