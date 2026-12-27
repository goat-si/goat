import Foundation

/// Settings text in the 9 locales of `Resources/Localizable.xcstrings`.
enum SettingsL10n {
    /// Text with a catalog key of its own.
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

    /// Text looked up by its English source. A literal, with or without values in it, takes this one.
    static func pair(en: GoatL10nSourceText, ko: GoatL10nSourceText, locale: Locale? = nil) -> String {
        GoatL10n.sourceText(en, ko: ko.text, locale: locale)
    }

    /// The same for English held in a constant. Generic, so text with a value in it is never read as a plain String here.
    @_disfavoredOverload
    static func pair(en: some StringProtocol, ko: String, locale: Locale? = nil) -> String {
        GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: String(en)), ko: ko, locale: locale)
    }
}
