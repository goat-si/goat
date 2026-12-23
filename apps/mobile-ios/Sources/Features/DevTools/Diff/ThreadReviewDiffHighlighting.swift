import SwiftUI

/// Colors for the lines of one file's diff: syntax, and the words that differ between a removed line and the one that
/// took its place.
struct ReviewDiffHighlight: Sendable, Equatable {
    /// By the line's place in the file's lineRows.
    var tokens: [Int: [SourceSyntaxToken]] = [:]
    var changedWords: [Int: [Range<Int>]] = [:]

    /// Longer lines are data, and comparing their words would only cost time.
    static let maxLineLength = 1_000
    static let maxWords = 200

    init() {}

    init(path: String, lines: [ReviewRenderableLineRow]) {
        let language = SourceSyntaxLanguage.detect(path: path)
        if language != .plain {
            // Each side is read as the file it was, so a comment or string over several lines keeps its color. A context
            // line is on both sides and takes the new one.
            tokenize(lines, language: language) { $0.change == .delete || $0.change == .context }
            tokenize(lines, language: language) { $0.change == .add || $0.change == .context }
        }
        var index = 0
        while index < lines.count {
            guard lines[index].change == .delete else { index += 1; continue }
            if Task.isCancelled { return }
            let removed = index..<(lines[index...].firstIndex { $0.change != .delete } ?? lines.count)
            let added = removed.upperBound..<(lines[removed.upperBound...].firstIndex { $0.change != .add } ?? lines.count)
            for (old, new) in zip(removed, added) {
                guard let words = Self.changedWords(old: lines[old].content, new: lines[new].content) else { continue }
                changedWords[old] = words.old
                changedWords[new] = words.new
            }
            index = added.upperBound
        }
    }

    private mutating func tokenize(
        _ lines: [ReviewRenderableLineRow], language: SourceSyntaxLanguage, side: (ReviewRenderableLineRow) -> Bool
    ) {
        let indices = lines.indices.filter { side(lines[$0]) }
        let text = indices.map { lines[$0].content }.joined(separator: "\n")
        let tokenized = SourceCodeSyntaxHighlighter.tokenizeLines(text, language: language)
        // A stray carriage return inside a line splits it in two. The colors would land on other lines then.
        guard tokenized.count == indices.count else { return }
        for (index, line) in zip(indices, tokenized) { tokens[index] = line }
    }

    /// The parts of two lines that differ, or nil when the lines have too little in common for that to help.
    static func changedWords(old: String, new: String) -> (old: [Range<Int>], new: [Range<Int>])? {
        guard old != new, old.utf8.count <= maxLineLength, new.utf8.count <= maxLineLength else { return nil }
        let (a, b) = (words(old), words(new))
        guard !a.isEmpty, !b.isEmpty, a.count <= maxWords, b.count <= maxWords else { return nil }
        // Longest common subsequence.
        let width = b.count + 1
        var lengths = [Int](repeating: 0, count: (a.count + 1) * width)
        for i in stride(from: a.count - 1, through: 0, by: -1) {
            for j in stride(from: b.count - 1, through: 0, by: -1) {
                lengths[i * width + j] = a[i].text == b[j].text
                    ? lengths[(i + 1) * width + j + 1] + 1
                    : max(lengths[(i + 1) * width + j], lengths[i * width + j + 1])
            }
        }
        var (keptOld, keptNew) = (Set<Int>(), Set<Int>())
        var (i, j) = (0, 0)
        var common = 0
        while i < a.count, j < b.count {
            if a[i].text == b[j].text {
                keptOld.insert(i)
                keptNew.insert(j)
                if !a[i].isSpace { common += a[i].range.count }
                i += 1
                j += 1
            } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
                i += 1
            } else {
                j += 1
            }
        }
        func size(_ words: [Word]) -> Int { words.reduce(0) { $0 + ($1.isSpace ? 0 : $1.range.count) } }
        // A rewritten line would be marked nearly whole, which says no more than its row color.
        guard common * 3 >= max(size(a), size(b)) else { return nil }
        return (merged(a, except: keptOld), merged(b, except: keptNew))
    }

    private struct Word {
        let text: Substring
        let range: Range<Int>
        let isSpace: Bool
    }

    /// Runs of letters and digits, runs of spaces, and every other character alone.
    private static func words(_ line: String) -> [Word] {
        enum Kind { case word, space, other }
        func kind(_ character: Character) -> Kind {
            if character.isLetter || character.isNumber || character == "_" { return .word }
            return character.isWhitespace ? .space : .other
        }
        var words: [Word] = []
        var (start, offset) = (line.startIndex, 0)
        while start < line.endIndex {
            let first = kind(line[start])
            var (end, length) = (line.index(after: start), 1)
            while first != .other, end < line.endIndex, kind(line[end]) == first {
                end = line.index(after: end)
                length += 1
            }
            words.append(Word(text: line[start..<end], range: offset..<(offset + length), isSpace: first == .space))
            (start, offset) = (end, offset + length)
        }
        return words
    }

    private static func merged(_ words: [Word], except kept: Set<Int>) -> [Range<Int>] {
        var ranges: [Range<Int>] = []
        for (index, word) in words.enumerated() where !kept.contains(index) {
            if let last = ranges.last, last.upperBound == word.range.lowerBound {
                ranges[ranges.count - 1] = last.lowerBound..<word.range.upperBound
            } else {
                ranges.append(word.range)
            }
        }
        return ranges
    }

    // MARK: - Drawing

    /// The line's text, plain until its colors are ready.
    func text(for line: ReviewRenderableLineRow, at index: Int, palette: GoatColorPalette, isDark: Bool) -> AttributedString {
        guard !line.content.isEmpty else { return AttributedString(" ") }
        var text: AttributedString
        if let tokens = tokens[index], !tokens.isEmpty {
            text = SourceCodeSyntaxHighlighter.attributedLine(tokens, palette: palette, isDark: isDark)
        } else {
            text = AttributedString(line.content)
            text.foregroundColor = palette.foreground.color
        }
        if let ranges = changedWords[index] {
            let ink = line.change == .delete ? palette.diffRemoveForeground : palette.diffAddForeground
            text.markCharacters(ranges, background: ink.color.opacity(isDark ? 0.32 : 0.2))
        }
        return text
    }
}

/// Finished highlights, so a file scrolled back into view has its colors at once.
@MainActor
final class ReviewDiffHighlightCache {
    static let shared = ReviewDiffHighlightCache()
    static let limit = 60

    /// The file itself is the key: its rows change when its patch does.
    private var highlights: [ReviewRenderableFile: ReviewDiffHighlight] = [:]
    private var order: [ReviewRenderableFile] = []

    func cached(_ file: ReviewRenderableFile) -> ReviewDiffHighlight? { highlights[file] }

    func highlight(_ file: ReviewRenderableFile) async -> ReviewDiffHighlight? {
        if let ready = highlights[file] { return ready }
        let work = Task.detached(priority: .userInitiated) { ReviewDiffHighlight(path: file.path, lines: file.lineRows) }
        let made = await withTaskCancellationHandler { await work.value } onCancel: { work.cancel() }
        guard !Task.isCancelled else { return nil }
        if highlights.updateValue(made, forKey: file) == nil { order.append(file) }
        while order.count > Self.limit { highlights[order.removeFirst()] = nil }
        return made
    }
}
