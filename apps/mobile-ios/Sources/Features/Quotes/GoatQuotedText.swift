import Foundation

/// A person's message as it is shown: the quote and their own words. Messages from before quotes were a field have the quote
/// written above the text.
struct GoatQuotedText: Equatable, Sendable {
    var quote: GoatQuotedMessage?
    var body: String
    /// The Markdown of a quote that is part of the text.
    var legacyQuoted: String?

    static func read(_ text: String, quote: GoatQuotedMessage?, hasAttachments: Bool) -> GoatQuotedText {
        // Only a message that starts with the mark can hold a quote, so every other one skips the core.
        guard quote == nil, text.utf8.first == UInt8(ascii: ">") else {
            // The model gets no quote with a command, also when a queued message was changed into one.
            return GoatQuotedText(quote: quote.flatMap { GoatQuoteCore.isCommand(text) ? nil : $0 }, body: text)
        }
        return LegacyQuoteCache.shared.split(text, hasAttachments: hasAttachments)
    }

    /// The quote for a composer that takes this message back. One that is written in the text keeps all its words.
    var composerQuote: GoatQuotedMessage? {
        guard let legacyQuoted, let quote else { return quote }
        return GoatQuotedMessage(excerpt: quote.excerpt, selectedText: legacyQuoted)
    }

    /// `words` with the quote written above them, for a new thread, which takes no quote of its own.
    func writingQuote(above words: String) -> String { composerQuote?.fallbackText(words) ?? words }

    /// The text to send when the person changed only their own words.
    func replacingBody(_ words: String) -> String {
        guard let legacyQuoted, let quote else { return words }
        return GoatQuotedMessage(excerpt: quote.excerpt, selectedText: legacyQuoted).fallbackText(words)
    }
}

/// Rows read their text on every pass, so a split is made once.
private final class LegacyQuoteCache: @unchecked Sendable {
    static let shared = LegacyQuoteCache()
    private struct Key: Hashable { let text: String, hasAttachments: Bool }
    private static let limit = 512
    private let lock = NSLock()
    private var known: [Key: GoatQuotedText] = [:]

    func split(_ text: String, hasAttachments: Bool) -> GoatQuotedText {
        let key = Key(text: text, hasAttachments: hasAttachments)
        if let held = lock.withLock({ known[key] }) { return held }
        let split = GoatQuoteCore.splitLegacy(text, hasAttachments: hasAttachments)
        let read = split.map { GoatQuotedText(quote: GoatQuotedMessage(excerpt: $0.excerpt), body: $0.body, legacyQuoted: $0.quoted) }
            ?? GoatQuotedText(body: text)
        lock.withLock {
            if known.count >= Self.limit { known.removeAll(keepingCapacity: true) }
            known[key] = read
        }
        return read
    }
}

extension ThreadMessageItem {
    /// The quote and the person's own words. Every other message is its whole text.
    var quotedText: GoatQuotedText {
        guard role == .user, inputAttribution == nil || inputAttribution == .human else { return GoatQuotedText(body: body) }
        return GoatQuotedText.read(body, quote: quote, hasAttachments: !attachments.isEmpty)
    }

    /// The message without a quote that is written in its text, for views that draw the quote themselves.
    var withoutLegacyQuote: ThreadMessageItem { quotedText.legacyQuoted == nil ? self : replacing(body: quotedText.body) }

    /// How a quote names this message: the host's ID, or the ID a message left with until the host has answered.
    var quotableID: String? { hostMessageID ?? clientRequestID }

    func hosted(as messageID: String?) -> ThreadMessageItem {
        var copy = self
        copy.hostMessageID = messageID
        return copy
    }
}

extension GoatBotChatRow {
    var quotedText: GoatQuotedText {
        guard kind == .user else { return GoatQuotedText(body: text) }
        return GoatQuotedText.read(text, quote: quote, hasAttachments: !attachments.isEmpty)
    }

    /// A row from this phone has the request ID of its message, which the host matches too.
    var quotableID: String? { hostMessageID ?? (id.hasPrefix("local-") ? id : nil) }
}

extension ThreadQueuedInputSummary {
    var quotedText: GoatQuotedText {
        guard isFromPerson else { return GoatQuotedText(body: text) }
        return GoatQuotedText.read(text, quote: quote, hasAttachments: !attachments.isEmpty)
    }
}

extension OutboxMessageEntry {
    var quotedText: GoatQuotedText { GoatQuotedText.read(text, quote: quote, hasAttachments: !attachments.isEmpty) }
}
