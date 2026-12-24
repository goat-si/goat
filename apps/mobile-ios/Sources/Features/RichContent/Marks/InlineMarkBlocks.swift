import Foundation

/// The blocks of a Markdown source that a mark cannot leave, without its code (Android InlineMarkBlocks.kt).
extension InlineMarkScanner {
    /// Reads the marks of every paragraph, list item, heading and table row.
    mutating func readBlocks() {
        var block: Int?
        var fence: InlineMarkLine?
        /// The column a line of the innermost list item starts at, 0 outside lists.
        var column = 0
        var start = 0
        while start < bytes.count {
            let end = bytes[start...].firstIndex(of: 0x0A).map { $0 + 1 } ?? bytes.count
            defer { start = end }
            var line = InlineMarkLine(self, start..<end)
            if let open = fence {
                if line.quotes >= open.quotes {
                    if line.closes(open) { fence = nil }
                    continue
                }
                fence = nil
            }
            if line.kind != .blank, !line.isItem, line.indent >= column + 4 {
                // Without a paragraph to continue this is indented code.
                guard block != nil else { continue }
                line.kind = .text
            }
            let continues = block != nil && line.kind == .text
            if line.isItem { column = line.indent } else if line.kind != .blank, !continues { column = min(column, line.indent) }
            if line.isItem || line.kind != .text, let open = block {
                readBlock(open..<start)
                block = nil
            }
            switch line.kind {
            case .text: block = block ?? start
            case .heading: readBlock(start..<end)
            case .tableRow: readBlock(start..<end, isTableRow: true)
            case .fence: fence = line
            case .blank, .rule: break
            }
        }
        if let block { readBlock(block..<bytes.count) }
    }
}

/// What a line of a source is, as far as marks need to know.
struct InlineMarkLine {
    enum Kind: Equatable {
        case blank, text, heading, tableRow
        /// A thematic break or the underline of a heading.
        case rule
        /// Bare: nothing after it, so it can close one.
        case fence(mark: UInt8, length: Int, isBare: Bool)
    }

    /// Block quote markers in front.
    private(set) var quotes = 0
    /// Columns in front of the content, after the quote markers.
    private(set) var indent = 0
    private(set) var isItem = false
    var kind = Kind.blank

    init(_ scan: InlineMarkScanner, _ line: Range<Int>) {
        let bytes = scan.bytes
        var end = line.upperBound
        while end > line.lowerBound, Self.isSpace(bytes[end - 1]) { end -= 1 }
        let rule = Self.ruleStart(bytes, line.lowerBound..<end)
        var index = line.lowerBound
        while true {
            while index < end, bytes[index] == 0x20 || bytes[index] == 0x09 {
                indent += bytes[index] == 0x09 ? 4 : 1
                index += 1
            }
            if index < end, bytes[index] == 0x3E, indent < 4 || isItem {
                quotes += 1
                indent = 0
                index += index + 1 < end && bytes[index + 1] == 0x20 ? 2 : 1
                continue
            }
            if index >= rule, Self.hasThreeMarks(bytes, index..<end) {
                kind = .rule
                return
            }
            guard let marker = Self.listMarker(bytes, index..<end) else { break }
            isItem = true
            indent += marker
            index += marker
        }
        guard index < end else { return }
        switch bytes[index] {
        case 0x7C: kind = .tableRow
        case 0x23:
            let level = scan.runLength(at: index, before: end)
            kind = level <= 6 && (index + level == end || Self.isSpace(bytes[index + level])) ? .heading : .text
        case 0x60, 0x7E:
            let mark = bytes[index], length = scan.runLength(at: index, before: end)
            let info = bytes[(index + length)..<end]
            kind = length >= 3 && (mark == 0x7E || !info.contains(0x60)) ? .fence(mark: mark, length: length, isBare: info.isEmpty) : .text
        default: kind = .text
        }
    }

    func closes(_ open: InlineMarkLine) -> Bool {
        guard case .fence(let mark, let length, true) = kind, case .fence(let openMark, let openLength, _) = open.kind else { return false }
        return !isItem && mark == openMark && length >= openLength && quotes == open.quotes && indent <= open.indent + 3
    }

    private static func isSpace(_ byte: UInt8) -> Bool { byte == 0x20 || (0x09...0x0D).contains(byte) }

    /// Where the end of the line is one rule character and blanks. Read once per line: every list marker in front asks again
    /// whether the rest is a rule.
    private static func ruleStart(_ bytes: [UInt8], _ line: Range<Int>) -> Int {
        guard let mark = bytes[line].last, [0x2D, 0x3D, 0x2A, 0x5F].contains(mark) else { return line.upperBound }
        var start = line.upperBound
        while start > line.lowerBound, bytes[start - 1] == mark || bytes[start - 1] == 0x20 || bytes[start - 1] == 0x09 { start -= 1 }
        return start
    }

    private static func hasThreeMarks(_ bytes: [UInt8], _ rule: Range<Int>) -> Bool {
        var count = 0
        for index in rule where bytes[index] != 0x20 && bytes[index] != 0x09 {
            count += 1
            if count == 3 { return true }
        }
        return false
    }

    /// The length of the list marker in front, without the space after it.
    private static func listMarker(_ bytes: [UInt8], _ line: Range<Int>) -> Int? {
        guard let first = bytes[line].first else { return nil }
        var length = 1
        if (0x30...0x39).contains(first) {
            while line.lowerBound + length < line.upperBound, (0x30...0x39).contains(bytes[line.lowerBound + length]) { length += 1 }
            guard length <= 9, line.lowerBound + length < line.upperBound, [0x2E, 0x29].contains(bytes[line.lowerBound + length]) else { return nil }
            length += 1
        } else if ![0x2D, 0x2A, 0x2B].contains(first) {
            return nil
        }
        let next = line.lowerBound + length
        return next == line.upperBound || isSpace(bytes[next]) ? length : nil
    }
}
