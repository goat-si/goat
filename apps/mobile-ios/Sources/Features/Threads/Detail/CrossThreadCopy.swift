import Foundation

/// Words of messages between threads and bots, in the app's nine languages (`Resources/Localizable.xcstrings`, the same words as
/// the web app's `chat.crossThread.*` and `composer.botTarget.*`). The English here shows only when a key is missing there.
enum CrossThreadCopy {
    private static func text(_ key: String, _ english: String, _ locale: Locale?, _ arguments: any CVarArg...) -> String {
        let format = GoatL10n.string(forKey: "cross_thread_\(key)", defaultValue: english, locale: locale)
        return arguments.isEmpty ? format : String(format: format, locale: locale ?? GoatL10n.activeLocale, arguments: arguments)
    }

    static func anotherThread(_ locale: Locale? = nil) -> String { text("another", "Another thread", locale) }
    static func sentTo(_ name: String, _ locale: Locale? = nil) -> String { text("sent_to", "Sent to %@", locale, name) }
    static func messagedInTurn(_ locale: Locale? = nil) -> String { text("messaged_in_turn", "Messaged in this turn", locale) }
    static func updates(_ count: Int, _ locale: Locale? = nil) -> String { text("updates", "%lld updates", locale, Int64(count)) }
    static func open(_ name: String, _ locale: Locale? = nil) -> String { text("open", "Open %@", locale, name) }
    static func showMessage(_ locale: Locale? = nil) -> String { text("show_message", "Show message", locale) }
    static func hideMessage(_ locale: Locale? = nil) -> String { text("hide_message", "Hide message", locale) }
    static func commandRefused(_ name: String, _ locale: Locale? = nil) -> String {
        text("command_refused", "Open %@'s chat to use this command", locale, name)
    }
}
