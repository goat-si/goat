import SwiftUI

/// Quoting a message of a bot chat with the next one.
extension GoatBotFullViewModel {
    /// A queued message that is being changed keeps the quote it has, so nothing new can be quoted meanwhile.
    var canQuoteReply: Bool { chatCanSend && queuedEdit == nil }

    /// The quote above the message box: that of the queued message being changed, or the draft's own.
    var shownComposerQuote: GoatQuotedMessage? { queuedEdit.map(\.quote) ?? composerQuote }

    func quoteReply(toRow rowID: String, selected: String? = nil) {
        guard let row = rows.first(where: { $0.id == rowID }) else { return }
        quoteReply(to: row, selected: selected)
    }

    /// Quotes the row, or the words selected in it, with the next message. The draft stays as it is.
    func quoteReply(to row: GoatBotChatRow, selected: String? = nil) {
        guard canQuoteReply else { return }
        let isPerson = row.kind == .user
        let words = isPerson ? row.plainText : row.workResult?.plainText ?? row.text
        guard let quote = GoatQuotedMessage.quoting(
            words, selected: selected, messageID: row.quotableID, author: isPerson ? GoatQuoteL10n.you(GoatL10n.activeLocale) : bot?.name,
            kind: isPerson ? .person : .bot, botID: isPerson ? nil : bot.map { HostScopedThreadID.rawThreadID(from: $0.id) }
        ) else { return }
        composerQuote = quote
        requestComposerFocusForCustomAnswer()
    }

    func removeComposerQuote() { composerQuote = nil }

    /// Shows the original of a sent quote in the chat, or its stored words when it is not here.
    func openQuote(_ quote: GoatQuotedMessage) {
        let original = quote.isElsewhere(than: chatID ?? "") ? nil : quote.messageId.flatMap { id in
            rows.first { $0.hostMessageID == id || $0.origin.clientRequestID == id || $0.id == id }
        }
        quoteReveal.open(quote, at: original?.id)
    }
}
