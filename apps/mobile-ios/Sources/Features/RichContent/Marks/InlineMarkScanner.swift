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

/// Reads marks as the host does (crates/goat2-contracts/src/inline_marks/parse.rs, Android InlineMarkScanner.kt, same vectors), in
/// one pass over UTF-8 bytes. A source has its blocks and code read first. Parsed text has no code left in it: callers
/// blank out what a mark must not reach into, and cut the original text at the ranges they get back.
struct InlineMarkScanner {
    /// A part of the text that stays, with the mark on it.
    struct Piece: Equatable {
        let range: Range<Int>
        let mark: InlineMark?
    }

    static let opener = Array(":mark[".utf8)
    /// Stands for a backslash the parser would take away (escapes). As long as it, so offsets stay.
    static let escape: UInt8 = 0x01
    /// Code spans with longer backtick runs are read as text.
    private static let maximumBackticks = 32

    let bytes: [UInt8]
    var isSource = false
    /// The source is still being written.
    var isLive = false
    /// The text was cut out of a message, so a closer may have lost its opener.
    var isExcerpt = false

    private struct OpenMark {
        let cut: Int
        /// The brackets that are open in its label, and a "\[" there that no "\]" has followed yet.
        var brackets = 0
        var escapedBracket: Int?
    }

    private var cuts: [Range<Int>] = []
    /// For the cut that opens a closed mark its mark, and the cuts that close one.
    private var opened: [Int: InlineMark] = [:]
    private var closers = Set<Int>()
    /// Where the unfinished end of a live source starts, and what stands there until the rest arrives.
    private(set) var unfinished: (start: Int, shown: String)?
    /// Backslashes outside code without which the parsed text would hold another mark, or end one elsewhere: of an opener, of a
    /// bracket in a label, and of a brace behind one.
    private(set) var escapes: [Int] = []

    init(_ bytes: [UInt8], isSource: Bool = false, isLive: Bool = false, isExcerpt: Bool = false) {
        self.bytes = bytes
        self.isSource = isSource
        self.isLive = isLive
        self.isExcerpt = isExcerpt
    }

    // MARK: - Texts

    /// False for nearly every text, which then is not scanned at all.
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
        let isCut = isExcerpt && source.hasSuffix("…")
        guard mayContain(source) || (isExcerpt && source.contains("]")) || (isCut && source.contains(":m")) else { return source }
        var scan = InlineMarkScanner(Array((isCut ? source.dropLast() : source[...]).utf8), isSource: true, isLive: isCut, isExcerpt: isExcerpt)
        scan.readBlocks()
        guard let pieces = scan.pieces else { return source }
        return String(decoding: pieces.flatMap { scan.bytes[$0.range] }, as: UTF8.self) + (isCut ? "…" : "")
    }

    /// A source that is still being written, without the start of a mark or of its attributes at the end.
    static func live(_ source: String) -> String {
        let endsInOpener = (1..<opener.count).contains { source.utf8.suffix($0).elementsEqual(opener.prefix($0)) }
        guard endsInOpener || mayContain(source) else { return source }
        var scan = InlineMarkScanner(Array(source.utf8), isSource: true, isLive: true)
        scan.readBlocks()
        guard let end = scan.unfinished else { return source }
        return String(decoding: scan.bytes[..<end.start], as: UTF8.self) + end.shown
    }

    /// The marks of parsed text. Nil when it holds no mark syntax.
    static func pieces(_ parsed: [UInt8]) -> [Piece]? {
        var scan = InlineMarkScanner(parsed)
        var start = 0
        for index in parsed.indices where parsed[index] == 0x0A && scan.isBlankLine(after: index) {
            scan.readBlock(start..<index)
            start = index
        }
        scan.readBlock(start..<parsed.count)
        return scan.pieces
    }

    /// The marks of a source, for the vectors.
    static func sourcePieces(_ source: String) -> [Piece]? {
        var scan = InlineMarkScanner(Array(source.utf8), isSource: true)
        scan.readBlocks()
        return scan.pieces
    }

    /// Whether the parser would take away a backslash that decides what a mark is.
    static func hasEscapes(_ source: String) -> Bool { guardingEscapes(source) != source }

    /// The source as the parser gets it, with the backslashes the scan of the parsed text needs (escapes) kept.
    static func guardingEscapes(_ source: String) -> String {
        guard mayContain(source), ["\\:mark[", "\\[", "\\]", "\\{"].contains(where: source.contains) else { return source }
        var scan = InlineMarkScanner(Array(source.utf8), isSource: true)
        scan.readBlocks()
        var bytes = scan.bytes
        for index in scan.escapes { bytes[index] = escape }
        return String(decoding: bytes, as: UTF8.self)
    }

    /// What the parser found to be code or a formula, with its backslash back. The scan takes the character out of all other text.
    static func restoringEscapes(_ text: String) -> String {
        guard text.utf8.contains(escape) else { return text }
        var bytes = Array(text.utf8)
        for index in bytes.indices.dropLast() where bytes[index] == escape && isGuarded(bytes[index + 1]) { bytes[index] = 0x5C }
        return String(decoding: bytes, as: UTF8.self)
    }

    // MARK: - One block

    var pieces: [Piece]? {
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

    /// The marks that are open at each of the positions, which go up. Nil when one of them has more than the limit.
    func openMarks(at positions: [Int], limit: Int) -> [[InlineMark]]? {
        var active: [InlineMark] = []
        var open: [[InlineMark]] = []
        var next = 0
        for position in positions {
            while next < cuts.count, cuts[next].lowerBound < position {
                if let mark = opened[next] { active.append(mark) } else if closers.contains(next) { active.removeLast() }
                next += 1
            }
            guard active.count <= limit else { return nil }
            open.append(active)
        }
        return open
    }

    /// Reads the marks of one paragraph, list item, heading or table row. A mark cannot leave it.
    mutating func readBlock(_ block: Range<Int>, isTableRow: Bool = false) {
        let end = block.upperBound
        let isLast = isLive && end == bytes.count
        var open: [OpenMark] = []
        var lastRuns: [Int]?
        // Backticks came that later text may close, so what follows may turn out to be code.
        var maybeCode = false
        var index = block.lowerBound
        while index < end {
            switch bytes[index] {
            case 0x5C where isSource && index + 1 < end && Self.isPunctuation(bytes[index + 1]):
                readEscape(at: index, before: end, open: &open)
                index += 2
            case Self.escape:
                cuts.append(index..<index + 1)
                index += index + 1 < end && Self.isGuarded(bytes[index + 1]) ? 2 : 1
            case 0x60 where isSource:
                let length = runLength(at: index, before: end)
                let runs = lastRuns ?? lastBacktickRuns(from: index, to: end)
                lastRuns = runs
                if length < runs.count, runs[length] > index {
                    index = endOfRun(of: length, from: index + length, to: end)
                } else {
                    if isLast, !isExcerpt { maybeCode = true }
                    index += length
                }
            case 0x3A where index == 0 || bytes[index - 1] != 0x3A:
                let isOpener = isOpener(at: index, before: end)
                if (isOpener && maybeCode) || (isLast && end - index < Self.opener.count && (!isExcerpt || end - index > 1) && Self.opener.starts(with: bytes[index..<end])) {
                    hold(index, "")
                    index = end
                } else if isOpener {
                    open.append(OpenMark(cut: cuts.count))
                    cuts.append(index..<index + Self.opener.count)
                    index += Self.opener.count
                } else {
                    index += 1
                }
            case 0x5B:
                if !open.isEmpty { open[open.count - 1].brackets += 1 }
                index += 1
            case 0x5D where maybeCode && !open.isEmpty:
                hold(index, "")
                index = end
            case 0x5D where !open.isEmpty || isExcerpt:
                index = closeBracket(at: index, before: end, isLast: isLast, open: &open)
            case 0x7C where isTableRow:
                open.removeAll()
                index += 1
            default:
                index += 1
            }
        }
    }

    /// The "]" at an index inside a mark: where to go on.
    private mutating func closeBracket(at index: Int, before end: Int, isLast: Bool, open: inout [OpenMark]) -> Int {
        let attributes = InlineMarkAttributes(bytes, at: index + 1, before: end, isLive: isLast)
        guard let mark = open.last else {
            guard attributes.isRecognized || (attributes.isCutOff && end - index > 2) else { return index + 1 }
            cuts.append(index..<attributes.end)
            return attributes.end
        }
        // "]{rank=1}" ends the mark even when the label left a bracket open.
        if mark.brackets > 0, !attributes.isRecognized {
            if attributes.isCutOff { hold(index, ""); return end }
            open[open.count - 1].brackets -= 1
            return index + 1
        }
        open.removeLast()
        if let bracket = mark.escapedBracket { escapes.append(bracket) }
        opened[mark.cut] = attributes.mark
        closers.insert(cuts.count)
        cuts.append(index..<attributes.end)
        if attributes.isCutOff { unfinished = (index, "]{rank=\(attributes.mark.rank) tone=\(attributes.mark.tone.name)}") }
        return attributes.end
    }

    /// "\[" and "\]" may be the two ends of a formula, and "\](" would be a link without its backslash. Those the parser reads.
    private mutating func readEscape(at index: Int, before end: Int, open: inout [OpenMark]) {
        switch bytes[index + 1] {
        case 0x3A where isOpener(at: index + 1, before: end): escapes.append(index)
        case 0x7B where index > 0 && (bytes[index - 1] == 0x5D || (index > 1 && bytes[index - 1] == 0x20 && bytes[index - 2] == 0x5D)):
            escapes.append(index)
        case 0x5B where open.last?.brackets == 0 && open.last?.escapedBracket == nil: open[open.count - 1].escapedBracket = index
        case 0x5D where open.last?.brackets == 0:
            if open.last?.escapedBracket != nil {
                open[open.count - 1].escapedBracket = nil
            } else if index + 2 >= end || bytes[index + 2] != 0x28 {
                escapes.append(index)
            }
        default: break
        }
    }

    /// Holds back the rest of a live source: what it means depends on what comes next.
    private mutating func hold(_ index: Int, _ shown: String) {
        unfinished = (index, shown)
        cuts.append(index..<bytes.count)
    }

    func isOpener(at index: Int, before end: Int) -> Bool {
        index + Self.opener.count <= end && bytes[index..<index + Self.opener.count].elementsEqual(Self.opener)
    }

    private func isBlankLine(after index: Int) -> Bool {
        var next = index + 1
        while next < bytes.count, bytes[next] == 0x20 || bytes[next] == 0x09 || bytes[next] == 0x0D { next += 1 }
        return next < bytes.count && bytes[next] == 0x0A
    }

    /// What a kept backslash can stand in front of: ":", "[", "]" and "{".
    private static func isGuarded(_ byte: UInt8) -> Bool { byte == 0x3A || byte == 0x5B || byte == 0x5D || byte == 0x7B }

    private static func isPunctuation(_ byte: UInt8) -> Bool {
        (0x21...0x2F).contains(byte) || (0x3A...0x40).contains(byte) || (0x5B...0x60).contains(byte) || (0x7B...0x7E).contains(byte)
    }

    // MARK: - Backticks

    func runLength(at index: Int, before end: Int) -> Int {
        var length = 1
        while index + length < end, bytes[index + length] == bytes[index] { length += 1 }
        return length
    }

    /// Where the last run of each number of backticks starts, so a run nothing closes costs no search.
    private func lastBacktickRuns(from start: Int, to end: Int) -> [Int] {
        var last = [Int](repeating: -1, count: Self.maximumBackticks + 1)
        var index = start
        while index < end {
            guard bytes[index] == 0x60 else { index += 1; continue }
            let length = runLength(at: index, before: end)
            if length < last.count { last[length] = index }
            index += length
        }
        return last
    }

    private func endOfRun(of length: Int, from start: Int, to end: Int) -> Int {
        var index = start
        while index < end {
            guard bytes[index] == 0x60 else { index += 1; continue }
            let run = runLength(at: index, before: end)
            index += run
            if run == length { return index }
        }
        return end
    }
}
