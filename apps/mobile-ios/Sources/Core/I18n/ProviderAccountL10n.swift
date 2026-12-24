import Foundation

/// Text about provider accounts. It is looked up in `Localizable.xcstrings` by its English like any other source text. The Korean
/// at the call is only the fallback for a missing entry.
enum ProviderAccountL10n {
    static func text(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText, locale: Locale? = nil) -> String {
        SettingsL10n.pair(en: en, ko: ko, locale: locale)
    }
}
