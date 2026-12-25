import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The message a person quotes with their own (`QuotedMessage` of goat2-contracts). The host looks up the whole original by
/// `messageId` for the model, so only the words to show are kept here. The names are those of the wire.
public struct GoatQuotedMessage: Codable, Sendable, Equatable, Hashable {
    public enum AuthorKind: String, Sendable { case person, bot, agent }

    public var excerpt: String
    /// The host's own ID of the original. Nil when it is not known.
    public var messageId: String?
    public var selectedText: String?
    public var authorLabel: String?
    public var authorKind: String?
    public var authorBotId: String?
    /// Set when the original is in another thread, and the machine when that thread is on another one.
    public var sourceThreadId: String?
    public var sourceMachineId: String?

    public init(
        excerpt: String, messageId: String? = nil, selectedText: String? = nil, authorLabel: String? = nil, authorKind: String? = nil,
        authorBotId: String? = nil, sourceThreadId: String? = nil, sourceMachineId: String? = nil
    ) {
        self.excerpt = excerpt
        self.messageId = messageId
        self.selectedText = selectedText
        self.authorLabel = authorLabel
        self.authorKind = authorKind
        self.authorBotId = authorBotId
        self.sourceThreadId = sourceThreadId
        self.sourceMachineId = sourceMachineId
    }

    /// Quotes a message by its own words, or by those `selected` in it. Nil for a message without words.
    static func quoting(
        _ markdown: String, selected: String? = nil, messageID: String?, author: String?, kind: AuthorKind?, botID: String? = nil
    ) -> GoatQuotedMessage? {
        guard !markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        let part = selected.flatMap(selection)
        return GoatQuotedMessage(
            excerpt: GoatQuoteCore.excerpt(part ?? markdown), messageId: name(messageID, limit: 256), selectedText: part,
            authorLabel: name(author, limit: 200), authorKind: kind?.rawValue, authorBotId: name(botID, limit: 256)
        )
    }

    /// Most characters of the selected words (QUOTE_SELECTION_MAX_CHARS of goat2-contracts).
    static let selectionLimit = 8_000

    /// Selected words as the host takes them: no control characters, and no more than it allows.
    private static func selection(_ words: String) -> String? {
        let lines = words.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let kept = lines.unicodeScalars.filter { $0 == "\n" || $0 == "\t" || $0.properties.generalCategory != .control }
        let text = String(String.UnicodeScalarView(kept)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }
        return String(String.UnicodeScalarView(text.unicodeScalars.prefix(selectionLimit)))
    }

    /// One line with single spaces and no control characters. An ID that is too long names nothing when it is cut, so it is left out.
    private static func name(_ value: String?, limit: Int) -> String? {
        guard let value else { return nil }
        let breaks = CharacterSet.whitespacesAndNewlines.union(.controlCharacters)
        let line = value.components(separatedBy: breaks).filter { !$0.isEmpty }.joined(separator: " ")
        guard !line.isEmpty else { return nil }
        guard line.unicodeScalars.count > limit else { return line }
        return limit == 200 ? String(String.UnicodeScalarView(line.unicodeScalars.prefix(limit))) : nil
    }

    /// The words this phone can show without the original.
    var storedText: String { selectedText ?? excerpt }

    /// Whether the original is somewhere else than in `threadID`.
    func isElsewhere(than threadID: String) -> Bool {
        if sourceMachineId != nil { return true }
        guard let sourceThreadId else { return false }
        return ComposerRemoteThreadIDParser.parse(threadID).rawThreadID != sourceThreadId
            && HostScopedThreadID.rawThreadID(from: threadID) != sourceThreadId
    }
}

// MARK: - Saved and sent forms

extension GoatQuotedMessage {
    /// The object of a log line, a queued input or an outbox payload.
    init?(wire: Any?) {
        guard let object = wire as? [String: Any], JSONSerialization.isValidJSONObject(object) else { return nil }
        self.init(json: LiveGoatCoreClientProjections.encodeJSON(object))
    }

    /// Nil for anything that is no valid quote.
    init?(json: String) {
        #if canImport(GoatClientCore)
        guard let quote = quotedReplyFromJson(json: json) else { return nil }
        self.init(quote)
        #else
        guard let quote = try? JSONDecoder().decode(GoatQuotedMessage.self, from: Data(json.utf8)) else { return nil }
        self = quote
        #endif
    }

    /// Nil when the quote breaks a limit of the host. A quote taken out of an old message can be longer than a selection may be, and
    /// then keeps its excerpt.
    var json: String? {
        #if canImport(GoatClientCore)
        if let json = quotedReplyToJson(quote: ffi) { return json }
        guard selectedText != nil else { return nil }
        var short = self
        short.selectedText = nil
        return quotedReplyToJson(quote: short.ffi)
        #else
        return (try? JSONEncoder().encode(self)).map { String(decoding: $0, as: UTF8.self) }
        #endif
    }

    /// The drafts file never holds a key, not even one that a quoted message has.
    var redactedForStorage: GoatQuotedMessage {
        var copy = self
        copy.excerpt = ComposerSecretScanner.redactedForStorage(excerpt)
        copy.selectedText = selectedText.map { ComposerSecretScanner.redactedForStorage($0) }
        return copy
    }

    var wireObject: [String: Any]? { json.flatMap(LiveGoatCoreClientProjections.parseJSONObject) }

    /// `text` with the quote written above it, for a host that does not know the field.
    func fallbackText(_ text: String) -> String {
        #if canImport(GoatClientCore)
        return quotedReplyFallbackText(quote: ffi, text: text)
        #else
        guard !GoatQuoteCore.isCommand(text) else { return text }
        return storedText.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n") + "\n\n" + text
        #endif
    }

    #if canImport(GoatClientCore)
    private init(_ quote: FfiQuotedMessage) {
        self.init(
            excerpt: quote.excerpt, messageId: quote.messageId, selectedText: quote.selectedText, authorLabel: quote.authorLabel,
            authorKind: quote.authorKind, authorBotId: quote.authorBotId, sourceThreadId: quote.sourceThreadId,
            sourceMachineId: quote.sourceMachineId
        )
    }

    private var ffi: FfiQuotedMessage {
        FfiQuotedMessage(
            excerpt: excerpt, messageId: messageId, selectedText: selectedText, authorLabel: authorLabel, authorKind: authorKind,
            authorBotId: authorBotId, sourceThreadId: sourceThreadId, sourceMachineId: sourceMachineId
        )
    }
    #endif
}

/// The shared rules for quotes (goat2-client-core `quoted_reply`). The app ships with the core. A build without it keeps the words
/// as they are and recognises no quote in an old message.
enum GoatQuoteCore {
    static func excerpt(_ markdown: String) -> String {
        #if canImport(GoatClientCore)
        return quotedReplyExcerpt(markdown: markdown)
        #else
        return String(markdown.trimmingCharacters(in: .whitespacesAndNewlines).prefix(300))
        #endif
    }

    /// A slash command never carries a quote: everything after its name is its argument.
    static func isCommand(_ text: String) -> Bool {
        #if canImport(GoatClientCore)
        return quotedReplyIsCommand(text: text)
        #else
        return text.hasPrefix("/")
        #endif
    }

    static func splitLegacy(_ text: String, hasAttachments: Bool) -> (quoted: String, excerpt: String, body: String)? {
        #if canImport(GoatClientCore)
        return quotedReplySplitLegacy(text: text, hasAttachments: hasAttachments).map { ($0.quoted, $0.excerpt, $0.body) }
        #else
        return nil
        #endif
    }
}
