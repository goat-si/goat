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
        guard MarkdownQuickLook.mayContain("![", in: paragraph), paragraph.contains("![") else { return nil }
        let text = paragraph as NSString
        let units = Array(paragraph.utf16)
        var pieces: [Piece] = []
        var cursor = 0
        func appendText(upTo end: Int) -> Bool {
            let between = text.substring(with: NSRange(location: cursor, length: end - cursor))
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !between.isEmpty { pieces.append(.text(between)) }
            return !between.isEmpty
        }
        for match in RustRichMarkdownBridge.findImages(in: paragraph) {
            let start = match.range.location
            let end = start + match.range.length
            let linked = start > 0 && units[start - 1] == 0x5B && end + 1 < units.count
                && units[end] == 0x5D && units[end + 1] == 0x28
            guard !linked else { continue }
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
        return balancingMarks(of: pieces)
    }

    /// A mark around an image covers the words on both sides of it. Texts that held nothing but its syntax are gone.
    private static func balancingMarks(of pieces: [Piece]) -> [Piece] {
        let texts = pieces.compactMap { if case .text(let text) = $0 { text } else { nil } }
        guard texts.contains(where: InlineMarkScanner.mayContain) else { return pieces }
        var balanced = InlineMarkScanner.balancing(texts)[...]
        return pieces.reduce(into: []) { result, piece in
            switch piece {
            case .text:
                let text = balanced.removeFirst()
                if !InlineMarkScanner.strip(text).allSatisfy(\.isWhitespace) { result.append(.text(text)) }
            case .images(let images):
                if case .images(let previous)? = result.last { result[result.count - 1] = .images(previous + images) } else { result.append(piece) }
            }
        }
    }
}
