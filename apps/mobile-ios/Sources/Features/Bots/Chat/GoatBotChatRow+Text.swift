import SwiftUI

/// What a person's message reads like. `text` stays as the host stores it, with capability markers and the instruction
/// block for the agent, because Retry sends it again. A quote above the words is shown on its own. A bot's words are not changed.
extension GoatBotChatRow {
    /// The words of the bubble. Links to threads stay links.
    var displayText: String { kind == .user ? ThreadUserMessageText.display(GoatBotThreadLinks.native(quotedText.body, namingMachine: true)) : text }

    /// The words where nothing draws links: Copy, Quote, Find, VoiceOver and the queued list.
    var plainText: String { kind == .user ? ThreadUserMessageText.plain(GoatBotThreadLinks.native(quotedText.body, namingMachine: true)) : text }

    /// What a list says for a message without words: how many photos, and the names of its documents.
    func attachmentLabel(_ locale: Locale) -> String {
        let photos = attachments.filter(GoatBotPageProjection.isMedia).count, names = GoatBotPageProjection.attachmentFallbackText(attachments)
        return [photos == 0 ? "" : BotL10n.chatPhotos(photos, locale), names].filter { !$0.isEmpty }.joined(separator: ", ")
    }

    /// The words as a draft, with capabilities as links again.
    var draftText: String { draftText(namingMachine: false) }

    /// `namingMachine` keeps the computer of a thread link, for words that go back to the same message.
    func draftText(namingMachine: Bool) -> String {
        kind == .user ? ThreadUserMessageText.draft(GoatBotThreadLinks.native(quotedText.body, namingMachine: namingMachine)) : text
    }
}

/// The words of a person's bubble. Everything stays as typed except references: a thread is a link, any other is `@label`.
enum GoatBotUserText {
    private static let referenceRegex = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]{1,512})\]\((goat-(?:thread|context|artifact)://v1/[^\s)]+)\)"#
    )

    static func attributed(_ text: String) -> AttributedString {
        linkingWebAddresses(in: references(text))
    }

    private static let addressDetector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

    /// A web address the person typed opens too. It keeps the words as typed.
    private static func linkingWebAddresses(in text: AttributedString) -> AttributedString {
        let plain = String(text.characters)
        guard plain.contains("://"), let addressDetector else { return text }
        let code = ComposerContextSerializer.closedCodeRanges(in: plain)
        var text = text
        for match in addressDetector.matches(in: plain, range: NSRange(plain.startIndex..., in: plain)) {
            guard let url = match.url, url.scheme == "https" || url.scheme == "http", let range = Range(match.range, in: plain),
                  plain[range].contains("://"), !code.contains(where: { $0.start < NSMaxRange(match.range) && match.range.location < $0.end }),
                  let linked = Range(range, in: text) else { continue }
            guard !text[linked].runs.contains(where: { $0.link != nil }) else { continue }
            text[linked].link = url
            text[linked].underlineStyle = .single
        }
        return text
    }

    private static func references(_ text: String) -> AttributedString {
        guard text.contains("](goat-"), let referenceRegex else { return AttributedString(text) }
        let source = text as NSString
        let code = ComposerContextSerializer.closedCodeRanges(in: text)
        var result = AttributedString(), cursor = 0
        for match in referenceRegex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let end = NSMaxRange(match.range)
            if code.contains(where: { $0.start < end && match.range.location < $0.end }) { continue }
            result += AttributedString(source.substring(with: NSRange(location: cursor, length: match.range.location - cursor)))
            let label = source.substring(with: match.range(at: 1)), target = source.substring(with: match.range(at: 2))
            if target.hasPrefix("goat-thread://") || GoatArtifactLink(target) != nil, let url = URL(string: target) {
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
