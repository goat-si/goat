import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The emphasis of `:mark[text]{rank=1..3 tone=neutral|good|warn|danger}`. Rank 1 is the strongest.
public struct InlineMark: Hashable, Sendable {
    public enum Tone: UInt8, CaseIterable, Sendable {
        case neutral, good, warn, danger

        init?(name: String) {
            guard let tone = Self.allCases.first(where: { $0.name == name.lowercased() }) else { return nil }
            self = tone
        }

        public var name: String {
            switch self {
            case .neutral: "neutral"
            case .good: "good"
            case .warn: "warn"
            case .danger: "danger"
            }
        }
    }

    public var rank = 2
    public var tone = Tone.neutral

    /// The mark in the four style bits above the parser's own (RustRichMarkdownStyle).
    var styleBits: UInt8 { UInt8((min(3, max(1, rank)) - 1) * 4 + Int(tone.rawValue) + 1) << 4 }

    init(rank: Int = 2, tone: Tone = .neutral) {
        self.rank = rank
        self.tone = tone
    }

    init?(styleBits: UInt8) {
        let code = Int(styleBits >> 4) - 1
        guard (0..<12).contains(code), let tone = Tone(rawValue: UInt8(code % 4)) else { return nil }
        self.init(rank: code / 4 + 1, tone: tone)
    }
}

/// Reads marks with the scanner of the host (Rust `inline_marks/parse.rs`). Without the core a mark stays the text it was written as.
/// Nearly every text holds none, so each call looks for the start of one before it hands the text over.
enum InlineMarkScanner {
    /// A part of a parsed text that stays, by its UTF-8 bytes there.
    struct Piece: Equatable {
        let range: Range<Int>
        let mark: InlineMark?
    }

    /// Stands for a backslash the parser would take away, as in Rust `feed.rs`.
    private static let escape: UInt8 = 0x01

    static func mayContain(_ text: String) -> Bool {
        var previous: UInt8 = 0
        for byte in text.utf8 {
            if byte == 0x5B, previous == 0x6B { return true } // "k["
            if byte == escape { return true }
            previous = byte
        }
        return false
    }

    /// The Markdown without mark syntax, for Copy, Share and one-line previews. Code keeps what it shows. An excerpt of a
    /// message may start inside a mark, and end in one before its "…".
    static func strip(_ source: String, isExcerpt: Bool = false) -> String {
        guard mayContain(source) || (isExcerpt && (source.contains("]") || (source.hasSuffix("…") && source.contains(":m")))) else { return source }
        #if canImport(GoatClientCore)
        return GoatClientCore.stripFeedMarks(text: source, excerpt: isExcerpt)
        #else
        return source
        #endif
    }

    /// A source that is still being written, without the start of a mark or of its attributes at the end.
    static func live(_ source: String) -> String {
        guard mayContain(source) || (1..<6).contains(where: { source.utf8.suffix($0).elementsEqual(":mark[".utf8.prefix($0)) }) else { return source }
        #if canImport(GoatClientCore)
        return GoatClientCore.holdBackUnfinishedMark(text: source)
        #else
        return source
        #endif
    }

    /// The marks of parsed text. Nil when it holds no mark syntax.
    static func pieces(_ parsed: String) -> [Piece]? {
        guard mayContain(parsed) else { return nil }
        #if canImport(GoatClientCore)
        return GoatClientCore.parsedMarkPieces(text: parsed)?.map { piece in
            Piece(range: Int(piece.utf8Start)..<Int(piece.utf8End), mark: piece.mark.map(InlineMark.init))
        }
        #else
        return nil
        #endif
    }

    /// Whether the parser would take away a backslash that decides what a mark is.
    static func hasEscapes(_ source: String) -> Bool { guardingEscapes(source) != source }

    /// The source as the parser gets it, with the backslashes kept that the marks of the parsed text need.
    static func guardingEscapes(_ source: String) -> String {
        guard mayContain(source), ["\\:mark[", "\\[", "\\]", "\\{"].contains(where: source.contains) else { return source }
        #if canImport(GoatClientCore)
        return GoatClientCore.keepMarkEscapes(text: source)
        #else
        return source
        #endif
    }

    /// What the parser found to be code or a formula, with its backslashes back.
    static func restoringEscapes(_ text: String) -> String {
        guard text.utf8.contains(escape) else { return text }
        #if canImport(GoatClientCore)
        return GoatClientCore.restoreMarkEscapes(text: text)
        #else
        return text
        #endif
    }

    /// The texts between the images of one paragraph, which are drawn one by one. A mark that goes on behind an image is closed
    /// before it and opened again after it, so every text has whole marks.
    static func balancing(_ parts: [String]) -> [String] {
        guard parts.count > 1, parts.contains(where: mayContain) else { return parts }
        #if canImport(GoatClientCore)
        guard let wraps = GoatClientCore.wrapMarksAroundParts(parts: parts, parsed: false) else { return parts.map { strip($0, isExcerpt: true) } }
        return zip(parts, wraps).map { $1.before + $0 + $1.after }
        #else
        return parts
        #endif
    }
}

#if canImport(GoatClientCore)
private extension InlineMark {
    init(_ mark: GoatClientCore.FfiInlineMark) {
        let tone: Tone = switch mark.tone {
        case .neutral: .neutral
        case .good: .good
        case .warn: .warn
        case .danger: .danger
        }
        self.init(rank: Int(mark.rank), tone: tone)
    }
}
#endif
