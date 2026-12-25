import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Quote reply for the words selected in a message. Nil where the message's own menu offers no Quote reply.
struct MessageSelectionQuote: Equatable {
    let title: String
    /// The message the words are from. The host finds the whole original by it.
    let messageID: String
    /// The whole message. It is quoted when nothing is selected.
    let message: String
    /// The chat whose composer takes the words.
    let chat: ObjectIdentifier
    /// Quotes the message in the composer, with the words that were selected in it.
    let perform: @MainActor (_ message: String, _ selected: String?) -> Void

    /// The same words into the same chat. Otherwise every text would be updated with each piece of a reply that is being written.
    static func == (one: Self, other: Self) -> Bool {
        one.title == other.title && one.messageID == other.messageID && one.message == other.message && one.chat == other.chat
    }

    @MainActor
    func quote(_ selected: String) {
        perform(message, selected.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : selected)
    }
}

private struct MessageSelectionQuoteKey: EnvironmentKey {
    static var defaultValue: MessageSelectionQuote? { nil }
}

private struct ThreadProseInkKey: EnvironmentKey {
    static let defaultValue: GoatHexColor? = nil
}

extension EnvironmentValues {
    var messageSelectionQuote: MessageSelectionQuote? {
        get { self[MessageSelectionQuoteKey.self] }
        set { self[MessageSelectionQuoteKey.self] = newValue }
    }

    /// The colour of a message's words instead of the palette's foreground, as in a reply that failed.
    var threadProseInk: GoatHexColor? {
        get { self[ThreadProseInkKey.self] }
        set { self[ThreadProseInkKey.self] = newValue }
    }
}

#if canImport(UIKit)
extension MessageSelectionQuote {
    /// The words of a range as Copy writes them: formulas as their source, and no trace of icons.
    static func words(of text: NSAttributedString, in range: NSRange) -> String {
        let range = NSIntersectionRange(range, NSRange(location: 0, length: text.length))
        guard range.length > 0 else { return "" }
        let words = NativeInlineMathAttachment.writingFormulas(in: text, range: range)?.string ?? (text.string as NSString).substring(with: range)
        return words.replacingOccurrences(of: "\u{FFFC}", with: "")
    }

    /// The system's edit menu with Quote reply behind its first group, which holds Copy.
    @MainActor
    func editMenu(for text: NSAttributedString, range: NSRange, suggested: [UIMenuElement]) -> UIMenu {
        let words = Self.words(of: text, in: range)
        let action = UIAction(title: title, image: UIImage(systemName: GoatBotBubbleAction.quoteReply.systemImage)) { _ in quote(words) }
        var children = suggested
        children.insert(action, at: min(1, children.count))
        return UIMenu(children: children)
    }
}

extension SelectableMarkdownTextView.Coordinator {
    @objc(textView:editMenuForTextInRange:suggestedActions:)
    func textView(_ textView: UITextView, editMenuForTextIn range: NSRange, suggestedActions: [UIMenuElement]) -> UIMenu? {
        let quoted = quote?.editMenu(for: textView.textStorage, range: range, suggested: suggestedActions)
        guard let bubbleMenu else { return quoted }
        var children = quoted?.children ?? suggestedActions
        children.insert(bubbleMenu.submenu, at: min(quoted == nil ? 1 : 2, children.count))
        return UIMenu(children: children)
    }
}
#endif
