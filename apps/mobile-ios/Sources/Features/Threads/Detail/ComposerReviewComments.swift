import Foundation

/// Review comments in a draft or a message. The text holds each as a `<review_comment>` block, which the agent reads. People see
/// the file, the lines and what was written.
enum ComposerReviewComments {
    /// A block starts its own line and holds no other one, so a tag typed in a sentence takes nothing with it.
    private static let block = try? NSRegularExpression(
        pattern: #"^<review_comment\b[^>\n]*>(?:(?!^<review_comment\b)[\s\S])*?</review_comment>"#, options: .anchorsMatchLines
    )

    /// The blocks outside code, each with the blank line that sets it apart.
    private static func ranges(in text: String) -> [(block: NSRange, whole: NSRange)] {
        guard text.contains("<review_comment"), let block else { return [] }
        let source = text as NSString, matches = block.matches(in: text, range: NSRange(location: 0, length: source.length))
        // The fences inside the comments open and close no code around them.
        let blanked = NSMutableString(string: text)
        for match in matches { blanked.replaceCharacters(in: match.range, with: String(repeating: " ", count: match.range.length)) }
        let code = ComposerContextSerializer.closedCodeRanges(in: blanked as String)
        // Two comments share the line between them.
        var taken = 0, leads = true
        return matches.compactMap { match in
            let range = match.range
            guard !code.contains(where: { $0.start <= range.location && range.location < $0.end }) else { return nil }
            var start = range.location, end = NSMaxRange(range)
            while start > taken, range.location - start < 2, source.character(at: start - 1) == 0x0A { start -= 1 }
            // Comments in front of the text leave no empty lines behind.
            leads = leads && start == taken
            if leads { while end < source.length, end - NSMaxRange(range) < 2, source.character(at: end) == 0x0A { end += 1 } }
            taken = end
            return (range, NSRange(location: start, length: end - start))
        }
    }

    /// The text without the comments, and the comments as they stand in it.
    static func split(_ text: String) -> (text: String, comments: [String]) {
        let found = ranges(in: text)
        guard !found.isEmpty else { return (text, []) }
        let source = text as NSString
        return (replacing(found.map(\.whole), in: source) { _ in "" }, found.map { source.substring(with: $0.block) })
    }

    static func join(_ text: String, _ comments: [String]) -> String {
        comments.isEmpty ? text : ([text].filter { !$0.isEmpty } + comments).joined(separator: "\n\n")
    }

    /// One removable chip per comment in the draft.
    static func chips(in draft: String) -> [ComposerDraftContextChip] {
        let source = draft as NSString
        return ranges(in: draft).enumerated().map { index, range in
            ComposerDraftContextChip(
                id: "review:\(index):\(range.block.location)", label: title(source.substring(with: range.block)), iconKind: .messageCircle,
                rangeUTF16Start: range.whole.location, rangeUTF16End: NSMaxRange(range.whole)
            )
        }
    }

    /// The comments as markdown in a sent message.
    static func display(_ text: String) -> String {
        written(text) { comment in
            let ticks = String(repeating: "`", count: max(3, longestTicks(comment.diff) + 1))
            let diff = comment.diff.isEmpty ? "" : "\n\n\(ticks)diff\n\(comment.diff)\n\(ticks)"
            return "**\(title(comment))**\n\n\(comment.text)\(diff)"
        }
    }

    /// The comments where nothing draws markdown.
    static func plain(_ text: String) -> String { written(text) { "\(title($0))\n\($0.text)" } }

    private static func written(_ text: String, _ make: (ReviewInlineComment) -> String) -> String {
        let source = text as NSString
        return replacing(ranges(in: text).map(\.block), in: source) { raw in
            ReviewCommentMarkup.parse(raw).first.map(make) ?? raw
        }
    }

    private static func replacing(_ ranges: [NSRange], in source: NSString, _ make: (String) -> String) -> String {
        var out = "", cursor = 0
        for range in ranges {
            out += source.substring(with: NSRange(location: cursor, length: range.location - cursor)) + make(source.substring(with: range))
            cursor = NSMaxRange(range)
        }
        return out + source.substring(from: cursor)
    }

    private static func title(_ raw: String) -> String {
        ReviewCommentMarkup.parse(raw).first.map(title) ?? GoatL10n.sourceText("Review comment", ko: "리뷰 댓글", locale: GoatL10n.activeLocale)
    }

    private static func title(_ comment: ReviewInlineComment) -> String {
        [(comment.filePath as NSString).lastPathComponent, ReviewRangeText.shown(comment.rangeLabel)].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private static func longestTicks(_ text: String) -> Int {
        text.split(whereSeparator: { $0 != "`" }).map(\.count).max() ?? 0
    }
}
