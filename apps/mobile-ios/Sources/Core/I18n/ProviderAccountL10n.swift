import Foundation

/// Text about provider accounts that is not in `Localizable.xcstrings` yet. It is looked up there by its English like any other
/// source text, so it is translated as soon as the entries exist; until then Korean reads Korean and other languages read English.
/// The keys are listed in `docs/design/devlog/2026-12-24-ios-b30-l5-multi-account-ux.md`.
enum ProviderAccountL10n {
    static func text(_ en: GoatL10nSourceText, _ ko: GoatL10nSourceText, locale: Locale? = nil) -> String {
        SettingsL10n.pair(en: en, ko: ko, locale: locale)
    }
}
