import SwiftUI

/// Text of Files and thread review, looked up in the string catalog by its English.
enum FilesL10n {
    static func text(_ en: GoatL10nSourceText, ko: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }
}
