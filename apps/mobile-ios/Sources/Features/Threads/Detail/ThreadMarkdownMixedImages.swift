import Foundation

/// A paragraph that mixes text and images, cut in reading order so the images draw between the words.
enum ThreadMarkdownMixedImages {
    enum Piece: Equatable {
        case text(String)
        case images([ThreadMarkdownImage])
    }

    /// Nil when the paragraph holds no image to draw. Image syntax in inline code, after a backslash or inside a link
    /// (`[![badge](src)](href)`) stays with the text.
    static func pieces(of paragraph: String) -> [Piece]? {
        guard paragraph.contains("![") else { return nil }
        let text = paragraph as NSString
        let units = Array(paragraph.utf16)
        let code = codeSpans(units)
        var counter = MarkdownScanCounter()
        var pieces: [Piece] = []
        var cursor = 0
        func appendText(upTo end: Int) -> Bool {
            let between = text.substring(with: NSRange(location: cursor, length: end - cursor))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !between.isEmpty { pieces.append(.text(between)) }
            return !between.isEmpty
        }
        for match in ThreadMarkdownImage.imageMatches(in: paragraph, counter: &counter) {
            let start = match.range.location
            let end = start + match.range.length
            let linked = start > 0 && units[start - 1] == 0x5B && end + 1 < units.count
                && units[end] == 0x5D && units[end + 1] == 0x28
            guard !linked, !isEscaped(units, at: start), !code.contains(where: { $0.contains(start) }) else { continue }
            let image = ThreadMarkdownImage(alt: match.alt, source: match.source)
            if !appendText(upTo: start), case .images(let previous)? = pieces.last {
                pieces[pieces.count - 1] = .images(previous + [image])
            } else {
                pieces.append(.images([image]))
            }
            cursor = end
        }
        guard !pieces.isEmpty else { return nil }
        _ = appendText(upTo: units.count)
        return pieces
    }

    private static func isEscaped(_ units: [UInt16], at index: Int) -> Bool {
        var slashes = 0
        while index - slashes > 0, units[index - slashes - 1] == 0x5C { slashes += 1 }
        return slashes % 2 == 1
    }

    /// Inline code: a run of backticks closes at the next run of the same length. One pass over the runs.
    private static func codeSpans(_ units: [UInt16]) -> [Range<Int>] {
        var runs: [(start: Int, length: Int)] = []
        var index = 0
        while index < units.count {
            guard units[index] == 0x60 else { index += 1; continue }
            var end = index
            while end < units.count, units[end] == 0x60 { end += 1 }
            runs.append((index, end - index))
            index = end
        }
        var positions: [Int: [Int]] = [:]
        for (order, run) in runs.enumerated() { positions[run.length, default: []].append(order) }
        var next: [Int: Int] = [:]
        var spans: [Range<Int>] = []
        var order = 0
        while order < runs.count {
            let run = runs[order]
            let same = positions[run.length] ?? []
            var cursor = next[run.length] ?? 0
            while cursor < same.count, same[cursor] <= order { cursor += 1 }
            next[run.length] = cursor
            if !isEscaped(units, at: run.start), cursor < same.count {
                let close = runs[same[cursor]]
                spans.append(run.start..<(close.start + close.length))
                order = same[cursor] + 1
            } else {
                order += 1
            }
        }
        return spans
    }
}
