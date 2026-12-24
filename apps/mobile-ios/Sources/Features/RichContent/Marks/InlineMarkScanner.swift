import Foundation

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

/// Finds marks in one pass over UTF-8 bytes (Android InlineMarkScanner.kt, same vectors). Callers blank out what a mark
/// must not reach into, such as code, and cut the original text at the ranges they get back.
enum InlineMarkScanner {
    /// A part of the text that stays, with the mark on it.
    struct Piece: Equatable {
        let range: Range<Int>
        let mark: InlineMark?
    }

    private static let opener = Array(":mark[".utf8)

    /// False for nearly every text, which then is not scanned at all.
    static func mayContain(_ text: String) -> Bool {
        var previous: UInt8 = 0
        for byte in text.utf8 {
            if byte == 0x5B, previous == 0x6B { return true } // "k["
            if byte == 0x7B, previous == 0x5D { return true } // "]{"
            previous = byte
        }
        return false
    }

    /// Nil when the text holds no mark syntax. An opener without its bracket and a closer without its opener are cut as well.
    static func pieces(_ bytes: [UInt8], escapes: Bool = false) -> [Piece]? {
        var cuts: [Range<Int>] = []
        /// For the cut that opens a closed mark its mark, and the cuts that close one.
        var opened: [Int: InlineMark] = [:]
        var closers = Set<Int>()
        /// Open brackets. A mark has the index of its cut, a plain bracket nil.
        var open: [Int?] = []
        var openMarks = 0
        var index = 0

        while index < bytes.count {
            switch bytes[index] {
            case 0x5C where escapes: // backslash
                index += 2
                continue
            case 0x3A where isOpener(bytes, at: index):
                open.append(cuts.count)
                openMarks += 1
                cuts.append(index..<index + opener.count)
                index += opener.count
                continue
            case 0x5B:
                open.append(nil)
            case 0x5D:
                let attributes = attributes(bytes, after: index + 1, inMark: openMarks > 0)
                let closesMark = openMarks > 0 && (open.last.flatMap { $0 } != nil || attributes?.isMark == true)
                if closesMark {
                    while let last = open.popLast() {
                        guard let cut = last else { continue }
                        openMarks -= 1
                        opened[cut] = attributes?.mark ?? InlineMark()
                        closers.insert(cuts.count)
                        break
                    }
                    let end = attributes?.end ?? index + 1
                    cuts.append(index..<end)
                    index = end
                    continue
                }
                if open.popLast() == nil, let attributes, attributes.isMark {
                    cuts.append(index..<attributes.end)
                    index = attributes.end
                    continue
                }
            case 0x0A where isBlankLine(bytes, after: index):
                open.removeAll()
                openMarks = 0
            default: break
            }
            index += 1
        }
        guard !cuts.isEmpty else { return nil }

        var pieces: [Piece] = []
        // Of nested marks the outer one counts.
        var active: [InlineMark] = []
        var position = 0
        for (index, cut) in cuts.enumerated() {
            if cut.lowerBound > position { pieces.append(Piece(range: position..<cut.lowerBound, mark: active.first)) }
            if let mark = opened[index] { active.append(mark) } else if closers.contains(index) { active.removeLast() }
            position = cut.upperBound
        }
        if position < bytes.count { pieces.append(Piece(range: position..<bytes.count, mark: nil)) }
        return pieces
    }

    /// The Markdown without mark syntax, for Copy, Share and one-line previews. Code keeps what it shows.
    static func strip(_ source: String) -> String {
        guard mayContain(source) else { return source }
        let bytes = Array(source.utf8)
        guard let pieces = pieces(InlineMarkCode.masked(bytes), escapes: true) else { return source }
        var kept: [UInt8] = []
        kept.reserveCapacity(bytes.count)
        for piece in pieces { kept.append(contentsOf: bytes[piece.range]) }
        return String(decoding: kept, as: UTF8.self)
    }

    /// How many bytes at the end of a text being written may still become an opener: ":" to ":mark".
    static func partialOpenerLength(_ text: String) -> Int {
        let tail = Array(text.utf8.suffix(opener.count))
        for length in (1..<opener.count).reversed() where tail.count >= length && tail.suffix(length).elementsEqual(opener.prefix(length)) {
            return tail.count > length && tail[tail.count - length - 1] == 0x3A ? 0 : length
        }
        return 0
    }

    private static func isOpener(_ bytes: [UInt8], at index: Int) -> Bool {
        index + opener.count <= bytes.count && bytes[index..<index + opener.count].elementsEqual(opener)
            && !(index > 0 && bytes[index - 1] == 0x3A)
    }

    private static func isBlankLine(_ bytes: [UInt8], after index: Int) -> Bool {
        var next = index + 1
        while next < bytes.count, bytes[next] == 0x20 || bytes[next] == 0x09 || bytes[next] == 0x0D { next += 1 }
        return next < bytes.count && bytes[next] == 0x0A
    }

    private struct Attributes {
        let end: Int
        let mark: InlineMark
        /// It names a rank or a tone, so it can only belong to a mark.
        let isMark: Bool
    }

    /// The `{...}` that starts at `start`. Nil when there is none or its content is prose. One that nobody closed gives up only
    /// the attributes it starts with: the words after them are the reply.
    private static func attributes(_ bytes: [UInt8], after start: Int, inMark: Bool) -> Attributes? {
        let isApart = start + 1 < bytes.count && bytes[start] == 0x20
        let start = isApart ? start + 1 : start
        guard start < bytes.count, bytes[start] == 0x7B else { return nil }
        var end = start + 1
        while end < bytes.count, ![0x7B, 0x7D, 0x5B, 0x5D, 0].contains(bytes[end]), !(bytes[end] == 0x0A && isBlankLine(bytes, after: end)) { end += 1 }
        let isClosed = end < bytes.count && bytes[end] == 0x7D

        var mark = InlineMark()
        var isMark = false, hasPair = false, isEmpty = true
        /// Behind the last attribute of the unbroken row at the start.
        var leadingEnd = start + 1
        var isLeading = true
        var index = start + 1
        while index < end {
            if [0x20, 0x09, 0x0A, 0x0D, 0x2C].contains(bytes[index]) { index += 1; continue }
            let wordStart = index
            while index < end, ![0x20, 0x09, 0x0A, 0x0D, 0x2C].contains(bytes[index]) { index += 1 }
            let word = bytes[wordStart..<index]
            isEmpty = false
            guard let separator = word.firstIndex(where: { $0 == 0x3D || $0 == 0x3A }), separator > wordStart,
                  separator + 1 < index || isClosed || index == bytes.count else {
                // "ran" at the very end of the text is an attribute that is still being written.
                if isLeading, index == bytes.count, "rank".utf8.starts(with: word) || "tone".utf8.starts(with: word) { leadingEnd = index }
                isLeading = false
                continue
            }
            hasPair = true
            if isLeading { leadingEnd = index }
            guard isLeading || isClosed else { continue }
            let value = String(decoding: word[(separator + 1)...], as: UTF8.self).trimmingCharacters(in: CharacterSet(charactersIn: "\"'"))
            switch String(decoding: word[..<separator], as: UTF8.self).lowercased() {
            case "rank":
                isMark = true
                if let rank = Int(value), (1...3).contains(rank) { mark.rank = rank }
            case "tone":
                isMark = true
                if let tone = InlineMark.Tone(name: value) { mark.tone = tone }
            default: break
            }
        }
        // Behind a space only braces that name a rank or tone belong to the mark, or the start of such braces.
        let isBeginning = inMark && !isClosed && end == bytes.count && !hasPair && (isEmpty || leadingEnd > start + 1)
        guard !isApart || isMark || isBeginning else { return nil }
        if isClosed { return isEmpty || hasPair ? Attributes(end: end + 1, mark: mark, isMark: isMark) : nil }
        guard inMark || isMark, leadingEnd > start + 1 || (isEmpty && end == bytes.count) else { return nil }
        return Attributes(end: isEmpty ? end : leadingEnd, mark: mark, isMark: isMark)
    }
}
