import Foundation

/// Route status (packages/client-runtime/src/state/providerInstanceDisplay.ts:111-170; CodexHomeRouteStatus.tsx:314-320).
enum SettingsProviderHomeStatus {
    static func needsSetup(driver: String, modelRoute: String?, state: String?) -> Bool {
        driver == "codex" ? ["not_linked", "failed"].contains(state ?? "") : SettingsProviderAccountInclusion.supportsHome(driver: driver) && modelRoute != "opencodex"
    }
    static func summary(driver: String, modelRoute: String?, state: String?, endpoint: String?, label: String?, reason: String?, machine: String, locale: Locale? = nil) -> String? {
        func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: locale) }
        if driver == "codex" && state == "not_running" { return localized("OpenCodex isn't running on \(machine).") }
        guard let modelRoute else { return nil }
        let address = endpoint ?? localized("Endpoint not verified")
        if driver != "codex" { return localized(modelRoute == "opencodex" ? "Uses OpenCodex Home · \(address)" : "Uses the provider's own settings") }
        if modelRoute == "default" { return localized("Uses Codex's own settings · \(address)") }
        switch state {
        case "connected": return label.map { localized("Home connected (\($0))") } ?? localized("Home connected")
        case "home": return localized("This machine is your OpenCodex Home.")
        case "reconnecting": return localized("Reconnecting to Home…")
        case "failed":
            let detail = reason ?? localized("Check OpenCodex and try again.")
            return localized("Home link failed: \(detail)")
        case "not_linked": return localized("Not linked to Home.")
        case "not_running": return localized("OpenCodex isn't running on \(machine).")
        default: return localized("OpenCodex Home status not checked. Check status.")
        }
    }
}
