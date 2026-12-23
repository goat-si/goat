import SwiftUI

/// What a person's message reads like. `text` stays as the host stores it, with capability markers and the instruction
/// block for the agent, because Retry sends it again. A bot's words are not changed.
extension GoatBotChatRow {
    /// The words of the bubble. Links to threads stay links.
    var displayText: String { kind == .user ? ThreadUserMessageText.display(text) : text }

    /// The words where nothing draws links: Copy, Quote, Find, VoiceOver and the queued list.
    var plainText: String { kind == .user ? ThreadUserMessageText.plain(text) : text }

    /// The words as a draft, with capabilities as links again.
    var draftText: String { kind == .user ? ThreadUserMessageText.draft(text) : text }
}

/// The words of a person's bubble. Everything stays as typed except references: a thread is a link, any other is `@label`.
enum GoatBotUserText {
    private static let referenceRegex = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]{1,512})\]\((goat-(?:thread|context)://v1/[^\s)]+)\)"#
    )

    static func attributed(_ text: String) -> AttributedString {
        guard text.contains("](goat-"), let referenceRegex else { return AttributedString(text) }
        let source = text as NSString
        let code = ComposerContextSerializer.closedCodeRanges(in: text)
        var result = AttributedString(), cursor = 0
        for match in referenceRegex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let end = NSMaxRange(match.range)
            if code.contains(where: { $0.start < end && match.range.location < $0.end }) { continue }
            result += AttributedString(source.substring(with: NSRange(location: cursor, length: match.range.location - cursor)))
            let label = source.substring(with: match.range(at: 1)), target = source.substring(with: match.range(at: 2))
            if target.hasPrefix("goat-thread://"), let url = URL(string: target) {
                var link = AttributedString(label)
                link.link = url
                link.underlineStyle = .single
                result += link
            } else {
                result += AttributedString("@" + label)
            }
            cursor = end
        }
        return result + AttributedString(source.substring(from: cursor))
    }
}
