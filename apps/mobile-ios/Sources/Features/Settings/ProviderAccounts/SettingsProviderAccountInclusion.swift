import Foundation

/// RN CodexHomeRouteStatus.tsx:45-60 and CodexHomeRouteStatus.logic.test.ts:45-61.
enum SettingsProviderAccountInclusion {
    static func signsInHere(driver: String, installed: Bool, canAuthenticate: Bool?) -> Bool {
        canAuthenticate == true || (driver == "acpRegistry" && installed)
    }
    static func supportsHome(driver: String) -> Bool {
        ["codex", "claudeAgent", "opencode", "pi"].contains(driver)
    }
    static func includes(driver: String, installed: Bool, canAuthenticate: Bool?) -> Bool {
        signsInHere(driver: driver, installed: installed, canAuthenticate: canAuthenticate) || supportsHome(driver: driver)
    }
}
