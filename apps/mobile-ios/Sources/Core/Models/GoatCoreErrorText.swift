import Foundation

/// Shows the messages of `GoatCoreError.rpcFailure` and `LiveStructuredRPCError` in the app's language.
///
/// They stay in English where they are made: code sorts errors by these words, the outbox saves them, and some come from the
/// Rust core. So they are translated where a person reads them. Any other message, such as one from the computer, is returned
/// as it is.
enum GoatCoreErrorText {
    static func shown(_ message: String, locale: Locale? = nil) -> String {
        let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard GoatSupportedLocale.resolve(from: locale ?? GoatL10n.activeLocale) != .en,
              let text = sentences.first(where: { $0.template == trimmed }) ?? patterns.lazy.compactMap({ match(trimmed, $0) }).first
        else { return message }
        return GoatL10n.sourceText(text, locale: locale)
    }

    /// For `localizedDescription`, which the bot composer, a resent branch and an opening thread still search for these English
    /// words. `GoatCoreError.userFacingMessage` translates them.
    static func described(_ message: String) -> String {
        connectionSentences.contains { $0.template == message } ? message : shown(message)
    }

    static let connectionBusy: GoatL10nSourceText = "Connection is busy right now. Please try again in a moment."
    static let sessionExpired: GoatL10nSourceText = "Session expired. Reconnect or sign in again."
    static let requestTimedOut: GoatL10nSourceText = "The request timed out. Please try again."
    static let machineOffline: GoatL10nSourceText = "Machine is offline. Try again once it reconnects."
    static let somethingWentWrong: GoatL10nSourceText = "Something went wrong. Try again."

    private static let connectionSentences: [GoatL10nSourceText] = [
        connectionBusy,
        requestTimedOut,
        machineOffline,
        "Host connection is busy. Please try again in a moment.",
        "Host connection reset. Reconnecting now.",
    ]

    private static let sentences: [GoatL10nSourceText] = connectionSentences + [
        sessionExpired,
        somethingWentWrong,
        "Session expired. Re-pair this machine to reconnect.",
        "Session for this machine expired. Re-pair to reconnect.",
        "Host RPC failed.",
        "Host request could not be completed. Please try again.",
        "Host request could not be encoded. Please try again.",
        "Request payload exceeds host frame size limit.",
        "Queued message attachments could not be recovered after restart.",
        "Outbox dispatch cancelled before delivery ack",
        "Environment disconnected before dispatch",
        "Outbox drain interrupted before dispatch",
        "Attached images exceed the 80 MB per-message limit.",
        "Host returned an invalid attachment upload target.",
        "Cannot upload an empty attachment.",
        "Invalid attachment name.",
        "Invalid attachment MIME type.",
    ]

    /// Messages with one value in them.
    private static let patterns: [@Sendable (String) -> GoatL10nSourceText] = [
        { "Host is busy (limit \($0) pending requests). Please retry in a moment." },
        { "Command '\($0)' is not supported on remote machines." },
        { "Cannot attach more than \($0) files in a single message." },
        { "Attachment '\($0)' exceeds the host upload size limit." },
        { "Attachment '\($0)' could not be read." },
        { "Attachment '\($0)' is not a regular file." },
        { "Attachment upload failed (HTTP \($0))." },
        { "Update GOAT 2 on the connected host to edit earlier messages and switch versions on \($0)." },
        { "This host runs an older GOAT 2; update it to use remote Files, terminal and Git on \($0)." },
        { "This host runs an older GOAT 2; update it to manage settings on \($0)." },
        { "This host runs an older GOAT 2; update it to manage storage on \($0)." },
        { "Update GOAT 2 on this machine to install or sign in to providers on \($0) from here." },
    ]

    /// Finds the value in a message by the English words around it.
    private static func match(_ message: String, _ pattern: @Sendable (String) -> GoatL10nSourceText) -> GoatL10nSourceText? {
        let around = pattern("").template.components(separatedBy: "%1$@")
        guard around.count == 2, message.count > around[0].count + around[1].count,
              message.hasPrefix(around[0]), message.hasSuffix(around[1]) else { return nil }
        return pattern(String(message.dropFirst(around[0].count).dropLast(around[1].count)))
    }
}
