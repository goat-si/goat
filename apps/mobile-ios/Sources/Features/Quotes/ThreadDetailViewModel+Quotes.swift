import SwiftUI

/// Quoting a message of a thread with the next one.
extension ThreadDetailViewModel {
    /// A queued message that is being changed keeps the quote it has, so nothing new can be quoted meanwhile.
    var canQuoteReply: Bool { editingQueuedEntry == nil }

    /// The quote above the message box: that of the queued message being changed, or the draft's own.
    var shownComposerQuote: GoatQuotedMessage? {
        editingQueuedEntry.map { $0.quotedText.quote } ?? composerQuote
    }

    /// Quotes the message with the next one. `text` is what the message reads, without a quote of its own,
    /// and `selected` the words chosen in it. The draft stays as it is.
    func quoteReply(to message: ThreadMessageItem, text: String, selected: String? = nil) {
        let isPerson = message.role == .user
        guard canQuoteReply, let quote = GoatQuotedMessage.quoting(
            text, selected: selected, messageID: message.quotableID,
            author: isPerson ? GoatQuoteL10n.you(GoatL10n.activeLocale) : message.authorLabel,
            kind: isPerson ? .person : .agent
        ) else { return }
        composerQuote = quote
        requestComposerFocus()
    }

    func removeComposerQuote() { composerQuote = nil }

    /// The quote that goes with this text. A command goes without one.
    func outgoingQuote(with text: String) -> GoatQuotedMessage? { GoatQuoteCore.isCommand(text) ? nil : composerQuote }

    /// Shows the original of a sent quote in the feed, or its stored words when it is not here.
    func openQuote(_ quote: GoatQuotedMessage) {
        let original = quote.isElsewhere(than: threadID) ? nil : quote.messageId.flatMap { id in
            branchVisibleMessages.first { $0.hostMessageID == id || $0.clientRequestID == id }
        }
        quoteReveal.open(quote, at: original?.id)
    }

    /// The same for a button that knows only the ID and the text of its message.
    func beginRewindEdit(targetRunID: String, messageID: String, text: String) {
        if let message = branchVisibleMessages.first(where: { $0.id == messageID }) {
            beginRewindEdit(targetRunID: targetRunID, message: message)
        } else {
            beginRewindEdit(targetRunID: targetRunID, originalText: text)
        }
    }

    /// Opens the edit of an earlier message with the person's own words. The quote stays with the message.
    func beginRewindEdit(targetRunID: String, message: ThreadMessageItem) {
        beginRewindEdit(targetRunID: targetRunID, originalText: message.quotedText.body)
        guard branchState.pendingRewindRunID == targetRunID else { return }
        branchState.rewindOriginalText = ThreadUserMessageText.draft(message.quotedText.body)
        branchState.rewindEditedText = branchState.rewindOriginalText
        branchState.rewindQuoted = message.quotedText
        branchState.rewindInputID = message.hostMessageID
    }
}

/// Scrolls the feed to the original of a quote, by the way Find in thread uses.
struct ThreadQuoteRevealModifier: ViewModifier {
    let viewModel: ThreadDetailViewModel
    @Binding var scrolledMessageID: String?

    func body(content: Content) -> some View {
        content
            .onChange(of: viewModel.quoteReveal.target) { _, target in
                guard let target else { return }
                scrolledMessageID = target.rowID
                viewModel.markFindReveal()
            }
            .modifier(GoatQuoteSheetModifier(reveal: viewModel.quoteReveal))
    }
}
