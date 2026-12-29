import Foundation

/// How one provider account ("instance") is told apart from the others: the brand it runs on, whether it is the driver's
/// built-in account, and its masked sign-in. Mirrors `providerInstanceDisplay.ts` and `apps/web/src/providers/view.ts`.
public enum ProviderAccountIdentity {
    /// Drivers whose accounts keep separate sign-ins (`SEPARATE_ACCOUNT_DRIVERS`, view.ts).
    public static let separateAccountDrivers = ["codex", "claudeAgent", "antigravity", "grok"]
    /// Every registry agent shares this driver, so two of them are two agents and never two accounts.
    static let registryDriver = "acpRegistry"

    private static let builtInInstanceIDs: Set<String> = [
        "codex", "claudeagent", "claude", "claudecloud", "antigravity", "grok", "cursor", "cursorcloud", "pi", "opencode",
        "muse", "fx", "omo", "mhc", "devincloud", "aside", "gemini", "acpregistry", "openai", "anthropic",
    ]

    static func trimmed(_ raw: String?) -> String? {
        guard let value = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }

    public static func supportsSeparateAccounts(_ driver: String?) -> Bool {
        trimmed(driver).map(separateAccountDrivers.contains) ?? false
    }

    /// The driver's built-in account has the driver's own name as its id. The host refuses to delete it.
    public static func isDefaultAccount(instanceID: String, driver: String) -> Bool {
        instanceID.caseInsensitiveCompare(driver) == .orderedSame
    }

    /// An account added next to the built-in one. Without a driver only an id that names a known brand counts ("codex_work").
    public static func isExtraAccount(instanceID: String?, driver: String?) -> Bool {
        guard let instanceID = trimmed(instanceID) else { return false }
        if let driver = trimmed(driver) {
            return driver != registryDriver && !isDefaultAccount(instanceID: instanceID, driver: driver)
        }
        guard !builtInInstanceIDs.contains(instanceID.lowercased()) else { return false }
        let kind = GoatProviderKind.resolve(instanceID)
        return kind != .generic && kind != .acp
    }

    /// The brand mark: the driver decides, so a Codex account named "work" is always drawn as Codex. The id and then the label
    /// are read only when the driver is missing or unknown. A registry agent may use the brand its name says.
    public static func kind(driver: String?, instanceID: String?, label: String?) -> GoatProviderKind {
        let compact = { (value: String?) in (value ?? "").lowercased().filter { $0.isLetter || $0.isNumber } }
        let stripped = { (value: String) -> String in
            var end = value.endIndex
            while end > value.startIndex {
                let prev = value.index(before: end)
                if value[prev].isASCII && value[prev].isNumber { end = prev } else { break }
            }
            return String(value[..<end])
        }
        let matches = { (value: String?, targets: Set<String>) -> Bool in
            let c = compact(value)
            return !c.isEmpty && (targets.contains(c) || targets.contains(stripped(c)))
        }
        let retiredDrivers: Set<String> = ["cursor", "cursorcloud", "cursoragent", "geminicli"]
        let retiredInstances: Set<String> = ["cursor", "cursorcloud", "cursoragent", "geminicli", "acpregistrygemini"]
        if matches(driver, retiredDrivers) ||
            (driver == registryDriver && (matches(instanceID, ["gemini", "acpregistrygemini"]) || matches(label, ["geminicli"]))) { return .generic }
        let byDriver = GoatProviderKind.resolve(driver)
        if byDriver != .generic, byDriver != .acp { return byDriver }
        if matches(instanceID, retiredInstances) || matches(label, ["geminicli"]) { return .generic }
        for raw in [instanceID, label] {
            let kind = GoatProviderKind.resolve(raw)
            if kind != .generic, kind != .acp { return kind }
        }
        if byDriver == .acp { return .acp }
        return [instanceID, label].contains { GoatProviderKind.resolve($0) == .acp } ? .acp : .generic
    }

    /// "Codex" for `codex`; nil without a driver.
    public static func driverName(_ driver: String?) -> String? {
        trimmed(driver).flatMap { SettingsProviderAccountsSelection.label(driver: $0, instanceID: nil) }
    }

    /// The sign-in of one entry of the providers frame: an address when the host reports one (masked), else what it calls the plan.
    static func accountLabel(entry: [String: Any]) -> String? {
        let auth = ((entry["probe"] as? [String: Any])?["auth"] as? [String: Any]) ?? (entry["auth"] as? [String: Any])
        let usage = entry["usage"] as? [String: Any]
        let candidates = [auth?["email"], usage?["accountLabel"], auth?["label"]].compactMap { trimmed($0 as? String) }
        return masked(candidates.first { $0.contains("@") } ?? trimmed(auth?["label"] as? String) ?? candidates.first)
    }

    /// Hides every address in a text and keeps the rest, such as the slot in "b•••@gmail.com (codex-2)" that tells two accounts
    /// apart. An address that cannot be hidden hides the whole text.
    static func masked(_ label: String?) -> String? {
        guard let label = trimmed(label) else { return nil }
        return maskedText(label) ?? "••••••@••••••"
    }

    /// [masked], or nil when the text holds an address that cannot be hidden.
    static func maskedText(_ label: String?) -> String? {
        guard let label = trimmed(label) else { return nil }
        let shown = label.replacing(/[^\s@<>()]+@[^\s@<>()]+/) { UsageFormatting.maskedAccount(String($0.output)) }
        let left = shown.replacing("•••@", with: "")
        return left.contains("@") || left.contains("＠") ? nil : shown
    }
}

/// Colours that mark an account. The host has no field for one yet, so a chosen or assigned colour is kept on the phone
/// (`ProviderAccentStore`).
public enum ProviderAccentPalette {
    /// The first swatch is the colour the PC picker starts from (`FALLBACK_ACCENT_COLOR`, ProviderAccentColorPicker.tsx).
    static let swatches: [GoatHexColor] = [
        GoatHexColor(hex: 0x2563EB), GoatHexColor(hex: 0x7C3AED), GoatHexColor(hex: 0xDB2777), GoatHexColor(hex: 0xDC2626),
        GoatHexColor(hex: 0xEA580C), GoatHexColor(hex: 0xCA8A04), GoatHexColor(hex: 0x16A34A), GoatHexColor(hex: 0x0891B2),
    ]

    static func parse(_ raw: String?) -> GoatHexColor? {
        guard let value = ProviderAccountIdentity.trimmed(raw), value.wholeMatch(of: /#[0-9a-fA-F]{6}/) != nil,
              let hex = UInt32(value.dropFirst(), radix: 16) else { return nil }
        return GoatHexColor(hex: hex)
    }

    /// "#2563EB", or nil for anything that is not `#RRGGBB` (`normalizeProviderAccentColor`).
    public static func normalized(_ raw: String?) -> String? { parse(raw)?.hexString }

    /// Spoken names of the swatches; a custom colour is read as its hex value.
    static func name(_ hex: String, locale: Locale) -> String {
        let names: [GoatL10nSourceText] = ["Blue", "Violet", "Pink", "Red", "Orange", "Yellow", "Green", "Cyan"]
        guard let index = swatches.firstIndex(where: { $0.hexString == hex }) else { return hex }
        return GoatL10n.sourceText(names[index], locale: locale)
    }

    /// The same id always starts at the same swatch, on every launch (FNV-1a; `Hasher` is seeded per process).
    static func startIndex(for instanceID: String) -> Int {
        var hash: UInt32 = 2_166_136_261
        for byte in instanceID.lowercased().utf8 { hash = (hash ^ UInt32(byte)) &* 16_777_619 }
        return Int(hash % UInt32(swatches.count))
    }
}
