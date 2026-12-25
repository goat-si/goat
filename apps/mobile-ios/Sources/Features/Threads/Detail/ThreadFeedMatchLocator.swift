import CoreGraphics
import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// A match to scroll to, in the message as it is written.
struct ThreadFeedMatchTarget: Equatable {
    let match: ConversationFindMatch
    let markdown: String
    /// The height of the find bar, which lies over the top of the feed.
    var cover: CGFloat = 0
}

/// Where a match of Find is drawn inside its message. Prose stands in text views that know their lines. Code, tables and closed
/// folds do not, so a match there is placed by its line between the prose above and below it.
enum ThreadFeedMatchPlace: Equatable {
    /// The characters of one drawn text, in UTF-16 units.
    case drawn(text: Int, range: NSRange)
    /// The middle of the line, in the coordinates of the drawn texts.
    case estimated(CGFloat)

    /// One text view of the message.
    struct DrawnText {
        let text: String
        let top: CGFloat
        let bottom: CGFloat
    }

    /// Letters and numbers next to a match that tell it from another one.
    private static let context = 40

    /// `texts` stand from top to bottom, all within `row`. The place of each in the message is looked up first. Only the text that holds the
    /// match is searched for it, so the same words in code, a table or a fold count for nothing. `markdown` is the message as written.
    static func find(_ match: ConversationFindMatch, of markdown: String, in texts: [DrawnText], row: ClosedRange<CGFloat>) -> Self {
        let plain = Letters(match.plain, isCode: codeLines(of: markdown)), wanted = plain.index(at: match.offset)
        // A mark or an emoji has no letter of its own. After the last letter of a text it can still be in that text.
        let hasLetters = plain.index(at: match.offset + match.length) > wanted
        var above = (letter: 0, y: row.lowerBound), below = (letter: plain.letters.count, y: row.upperBound)
        for (index, (text, source)) in zip(texts, sources(of: texts, in: plain)).enumerated() {
            guard let source else { continue }
            if source.upperBound == wanted, !hasLetters, let range = occurrence(of: match, plain: plain, in: text.text, from: source.lowerBound, exactly: true) {
                return .drawn(text: index, range: range)
            } else if source.upperBound <= wanted {
                above = (source.upperBound, text.bottom)
            } else if source.lowerBound > wanted {
                below = (source.lowerBound, text.top)
                break
            } else if let range = occurrence(of: match, plain: plain, in: text.text, from: source.lowerBound) {
                return .drawn(text: index, range: range)
            } else {
                return .estimated(text.top + (text.bottom - text.top) * CGFloat(wanted - source.lowerBound) / CGFloat(max(1, source.count)))
            }
        }
        // Lines between the two texts. Those without a letter count too, code has them, but not at the edges, where the fences stood.
        let first = plain.line(ofLetter: above.letter), last = max(first, plain.line(ofLetter: below.letter - 1))
        let line = min(max(plain.line(ofCharacter: match.offset), first), last)
        return .estimated(above.y + (below.y - above.y) * (CGFloat(line - first) + 0.5) / CGFloat(last - first + 1))
    }

    /// Which lines of the searchable text are code. It has the lines of the message without those of the fences
    /// (`ConversationFindEngine.plainFindText`).
    private static func codeLines(of markdown: String) -> [Bool] {
        var lines: [Bool] = [], fence: Substring?
        for line in markdown.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let text = line.drop { $0 == " " || $0 == "\t" }
            guard text.hasPrefix("```") || text.hasPrefix("~~~") else {
                lines.append(fence != nil)
                continue
            }
            let marks = text.prefix { $0 == text.first }
            if let open = fence {
                if marks.hasPrefix(open), text.dropFirst(marks.count).allSatisfy(\.isWhitespace) { fence = nil }
            } else {
                fence = marks
            }
        }
        return lines
    }

    /// The letters of the message that each text draws, nil for a text that is not from the message.
    private static func sources(of texts: [DrawnText], in plain: Letters) -> [Range<Int>?] {
        var cursor = 0
        var sources = texts.map { text -> Range<Int>? in
            let letters = Letters(text.text).letters
            guard let start = plain.start(of: letters, from: cursor) else { return nil }
            cursor = min(plain.letters.count, start + letters.count)
            return start..<cursor
        }
        // Drawing can add a few letters. The next text says where this one ended.
        var next = plain.letters.count
        for index in sources.indices.reversed() {
            guard let source = sources[index] else { continue }
            sources[index] = source.lowerBound..<max(source.lowerBound, min(source.upperBound, next))
            next = source.lowerBound
        }
        return sources
    }

    /// The occurrence with the most of the same letters around it, then the one nearest to where the source has it. `exactly` takes only one
    /// after the same number of letters.
    private static func occurrence(
        of match: ConversationFindMatch, plain: Letters, in text: String, from source: Int, exactly: Bool = false
    ) -> NSRange? {
        let characters = Array(match.plain), from = min(max(0, match.offset), characters.count), to = min(characters.count, from + max(0, match.length))
        let start = plain.index(at: from), end = plain.index(at: to), drawn = Letters(text)
        func score(_ first: Int, _ last: Int) -> Int {
            var before = 0, after = 0
            while before < context, start > before, first > before, plain.letters[start - before - 1] == drawn.letters[first - before - 1] { before += 1 }
            while after < context, end + after < plain.letters.count, last + after < drawn.letters.count,
                  plain.letters[end + after] == drawn.letters[last + after] { after += 1 }
            return before + after
        }
        let found = ConversationFindEngine.findOccurrences(in: text, query: String(characters[from..<to])).map { item in
            let first = drawn.index(at: item.offset)
            return (item: item, score: score(first, drawn.index(at: item.offset + item.length)), distance: abs(first - (start - source)))
        }.filter { !exactly || $0.distance == 0 }
        guard let best = found.max(by: { ($0.score, -$0.distance) < ($1.score, -$1.distance) }) else { return nil }
        let lower = text.index(text.startIndex, offsetBy: best.item.offset), upper = text.index(lower, offsetBy: best.item.length)
        return NSRange(lower..<upper, in: text)
    }

    /// The letters and numbers of a text without case. Drawing changes the marks, bullets and spaces between them, never these.
    private struct Letters {
        let letters: [Character]
        /// For each character how many letters come before it.
        private let before: [Int]
        private let lineOfCharacter: [Int]
        private let characterOfLetter: [Int]

        private let isCode: [Bool]

        init(_ text: String, isCode: [Bool] = []) {
            var letters: [Character] = [], before: [Int] = [], lines: [Int] = [], characters: [Int] = [], line = 0, index = 0
            for character in text {
                before.append(letters.count)
                lines.append(line)
                if character.isNewline { line += 1 }
                if character.isLetter || character.isNumber {
                    letters.append(ConversationFindEngine.foldCharacter(character))
                    characters.append(index)
                }
                index += 1
            }
            self.letters = letters
            self.before = before
            lineOfCharacter = lines
            characterOfLetter = characters
            self.isCode = isCode
        }

        func index(at character: Int) -> Int {
            character < 0 ? 0 : character < before.count ? before[character] : letters.count
        }

        func line(ofCharacter character: Int) -> Int {
            lineOfCharacter.isEmpty ? 0 : lineOfCharacter[min(max(0, character), lineOfCharacter.count - 1)]
        }

        func line(ofLetter letter: Int) -> Int {
            characterOfLetter.isEmpty ? 0 : line(ofCharacter: characterOfLetter[min(max(0, letter), characterOfLetter.count - 1)])
        }

        private func isCode(letter: Int) -> Bool {
            let line = line(ofLetter: letter)
            return line < isCode.count && isCode[line]
        }

        /// Where a drawn text starts, which is never code. Its first letters can stand in several places, then the longest agreement tells.
        func start(of text: [Character], from cursor: Int) -> Int? {
            let head = text.prefix(16)
            guard !head.isEmpty, cursor + head.count <= letters.count else { return nil }
            var best: (start: Int, length: Int)?
            for start in cursor...letters.count - head.count where letters[start] == head[0] && letters[start..<start + head.count] == head && !isCode(letter: start) {
                var length = head.count
                while length < min(400, text.count), start + length < letters.count, letters[start + length] == text[length] { length += 1 }
                if length > best?.length ?? 0 { best = (start, length) }
                // Texts come in order, so the first one that agrees as a whole is it.
                if length >= min(400, text.count) { break }
            }
            return best?.start
        }
    }
}

/// How far a feed is scrolled to show a match.
enum ThreadFeedMatchOffset {
    /// Kept free around the line. The button to the newest message lies over the bottom edge.
    static let topMargin: CGFloat = 12
    static let bottomMargin: CGFloat = 54

    /// `atBottom` is the offset at which the message ends at the bottom edge. A line that shows there leaves the feed at it, as for any
    /// short message. Another one goes to the upper third of what is visible between `cover` and the bottom edge.
    static func offset(line: ClosedRange<CGFloat>, atBottom: CGFloat, viewport: CGFloat, insetTop: CGFloat, cover: CGFloat) -> CGFloat {
        let top = atBottom + insetTop
        if line.lowerBound >= top + cover + topMargin, line.upperBound <= top + viewport - bottomMargin { return atBottom }
        return (line.lowerBound + line.upperBound) / 2 - insetTop - cover - max(0, viewport - cover) / 3
    }
}

#if canImport(UIKit)
extension ThreadFeedMatchPlace {
    /// The line of the match in the coordinates of the feed's content.
    @MainActor
    static func line(of match: ConversationFindMatch, markdown: String, in row: ThreadFeedRowFrame, of scroll: UIScrollView) -> ClosedRange<CGFloat> {
        var views: [(view: UITextView, frame: CGRect)] = []
        func visit(_ view: UIView) {
            if let text = view as? UITextView {
                let frame = text.convert(text.bounds, to: scroll)
                if !text.isHidden, text.textStorage.length > 0, frame.midY >= row.minY, frame.midY <= row.maxY { views.append((text, frame)) }
                return
            }
            view.subviews.forEach(visit)
        }
        visit(scroll)
        views.sort { $0.frame.minY < $1.frame.minY }
        let texts = views.map { DrawnText(text: $0.view.textStorage.string, top: $0.frame.minY, bottom: $0.frame.maxY) }
        switch find(match, of: markdown, in: texts, row: row.minY...max(row.minY, row.maxY)) {
        case .estimated(let y):
            return y...y
        case .drawn(let index, let range):
            let (view, frame) = views[index]
            if let start = view.position(from: view.beginningOfDocument, offset: range.location),
               let end = view.position(from: start, offset: range.length), let span = view.textRange(from: start, to: end) {
                let rect = view.convert(view.firstRect(for: span), to: scroll)
                if rect.minY.isFinite, rect.maxY.isFinite, rect.maxY >= frame.minY, rect.minY <= frame.maxY { return rect.minY...rect.maxY }
            }
            let y = frame.minY + frame.height * CGFloat(range.location) / CGFloat(max(1, view.textStorage.length))
            return y...y
        }
    }
}
#endif
