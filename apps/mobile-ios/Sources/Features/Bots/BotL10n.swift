import Foundation

/// Bot copy that has no `GoatL10nKey`, in all nine languages of the app. Every language is a parameter, so a missing
/// translation does not compile. Counts use forms that read right for any number.
enum BotL10n {
    static func text(
        _ locale: Locale,
        en: @autoclosure () -> String,
        de: @autoclosure () -> String,
        es: @autoclosure () -> String,
        fr: @autoclosure () -> String,
        ja: @autoclosure () -> String,
        ko: @autoclosure () -> String,
        ptBR: @autoclosure () -> String,
        ru: @autoclosure () -> String,
        zh: @autoclosure () -> String
    ) -> String {
        switch GoatSupportedLocale.resolve(from: locale) {
        case .en: en()
        case .de: de()
        case .es: es()
        case .fr: fr()
        case .ja: ja()
        case .ko: ko()
        case .ptBR: ptBR()
        case .ru: ru()
        case .zh: zh()
        }
    }
}
