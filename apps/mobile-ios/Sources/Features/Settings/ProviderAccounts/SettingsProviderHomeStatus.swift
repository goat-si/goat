import Foundation

/// Route status (packages/client-runtime/src/state/providerInstanceDisplay.ts:111-170; CodexHomeRouteStatus.tsx:314-320).
enum SettingsProviderHomeStatus {
    static func needsSetup(driver: String, modelRoute: String?, state: String?) -> Bool {
        driver == "codex" ? ["not_linked", "failed"].contains(state ?? "") : SettingsProviderAccountInclusion.supportsHome(driver: driver) && modelRoute != "opencodex"
    }
    static func summary(driver: String, modelRoute: String?, state: String?, endpoint: String?, label: String?, reason: String?, machine: String) -> String? {
        if driver == "codex" && state == "not_running" { return "OpenCodex isn't running on \(machine)." }
        guard let modelRoute else { return nil }
        if driver != "codex" { return modelRoute == "opencodex" ? "Uses OpenCodex Home · \(endpoint ?? "Endpoint not verified")" : "Uses the provider's own settings" }
        if modelRoute == "default" { return "Uses Codex's own settings · \(endpoint ?? "Endpoint not verified")" }
        switch state {
        case "connected": return label.map { "Home connected (\($0))" } ?? "Home connected"
        case "home": return "This machine is your OpenCodex Home."
        case "reconnecting": return "Reconnecting to Home…"
        case "failed": return "Home link failed: \(reason ?? "Check OpenCodex and try again.")"
        case "not_linked": return "Not linked to Home."
        case "not_running": return "OpenCodex isn't running on \(machine)."
        default: return "OpenCodex Home status not checked. Check status."
        }
    }
}
