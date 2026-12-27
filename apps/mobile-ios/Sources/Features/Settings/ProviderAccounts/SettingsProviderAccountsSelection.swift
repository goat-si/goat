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

    static func prompt(foundLabel: String?, requestedLabel: String?, locale: Locale? = nil) -> String {
        if let foundLabel, !foundLabel.isEmpty { return GoatL10n.sourceText("Set up \(foundLabel).", locale: locale) }
        if let requestedLabel, !requestedLabel.isEmpty {
            return GoatL10n.sourceText("\(requestedLabel) isn't on this environment yet. Add it in web or desktop Settings, then sign in here.", locale: locale)
        }
        return GoatL10n.sourceText("The agent asked you to set up a provider on this environment.", locale: locale)
    }
    /// Provider names from packages/contracts/src/model.ts:214-225.
    static func label(driver: String?, instanceID: String?) -> String? {
        let names = ["antigravity": "Antigravity", "codex": "Codex", "claudeAgent": "Claude", "cursor": "Cursor", "cursorCloud": "Cursor", "gemini-cli": "Gemini CLI", "geminiCli": "Gemini CLI",
                     "grok": "Grok", "fx": "fx", "muse": "Muse Code", "acpRegistry": "ACP Registry", "pi": "Pi", "opencode": "OpenCode", "aside": "Aside"]
        guard let driver, !driver.isEmpty else { return instanceID }
        return names[driver] ?? driver
    }

    /// The name the person typed, else `accountName`, what the sign-in says the account is, else the slot. An extra account
    /// called like its provider still reads "Codex 3", never a second "Codex" (providerInstanceDisplay.ts, packages/goat2-client).
    static func displayName(driver: String, instanceID: String, displayName: String?, accountName: String? = nil, modelRoute: String?) -> String {
        func humanize(_ value: String) -> String {
            let separated = value.replacingOccurrences(of: "([a-z])([A-Z])", with: "$1 $2", options: .regularExpression)
                .replacingOccurrences(of: "[_-]+", with: " ", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return separated.split(whereSeparator: \.isWhitespace).map { word in
                guard let first = word.first else { return "" }
                return String(first).uppercased() + String(word.dropFirst())
            }.joined(separator: " ")
        }
        let trimmed = displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let explicit = trimmed.flatMap { $0.isEmpty ? nil : $0 }
        let compactID = instanceID.lowercased().filter { $0.isLetter || $0.isNumber }
        if driver == "acpRegistry", ["gemini", "acpregistrygemini"].contains(compactID), explicit == nil || explicit == "Gemini" { return "Gemini CLI" }
        let automatic = ProviderAccountIdentity.maskedText(accountName)
        let known = ["antigravity", "codex", "claudeAgent", "cursor", "cursorCloud", "gemini-cli", "geminiCli", "grok", "fx", "muse", "acpRegistry", "pi", "opencode", "aside"]
        let kind = known.contains(driver) ? (label(driver: driver, instanceID: nil) ?? humanize(driver)) : humanize(driver)
        let value: String
        if let explicit, explicit != kind { value = explicit }
        else if let automatic, driver != ProviderAccountIdentity.registryDriver { value = automatic }
        else if instanceID.caseInsensitiveCompare(driver) != .orderedSame {
            let humanized = humanize(instanceID)
            value = humanized.isEmpty ? kind : humanized
        } else { value = kind }
        if driver == "codex", modelRoute == "opencodex", !value.hasSuffix("OpenCodex Home") { return value + " · OpenCodex Home" }
        return value
    }
}
