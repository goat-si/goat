import Foundation

/// Lightweight Settings-scoped localization lookup backed by the consolidated
/// `Resources/Localizable.xcstrings` catalog (811+ keys) with English defaults preserved for tests.
enum SettingsL10n {
    static func string(
        _ key: String,
        en: String,
        ko: String? = nil,
        locale: Locale? = nil
    ) -> String {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        let resolved = GoatL10n.string(forKey: key, defaultValue: en, locale: effectiveLocale)
        if resolved != en {
            return resolved
        }
        if let ko, GoatL10n.isKoreanLocale(effectiveLocale) {
            return ko
        }
        return en
    }

    static func pair(en: String, ko: String, locale: Locale? = nil) -> String {
        let effectiveLocale = locale ?? GoatL10n.activeLocale
        return GoatL10n.isKoreanLocale(effectiveLocale) ? ko : en
    }
}
