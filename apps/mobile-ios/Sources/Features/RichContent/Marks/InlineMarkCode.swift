import Foundation

/// Blanks out the code of a Markdown source, so the mark scan of a source cannot reach into it.
enum InlineMarkCode {
    /// The same length, with the content of fences and code spans as NUL bytes.
    static func masked(_ bytes: [UInt8]) -> [UInt8] {
        var masked = bytes
        var fence: (mark: UInt8, length: Int)?
        var line = 0
        var paragraph = 0
        /// Four spaces after a blank line are code, but not below a list item.
        var followsBlank = true, isInList = false
        while line < bytes.count {
            let end = bytes[line...].firstIndex(of: 0x0A) ?? bytes.count
            let marker = fenceMarker(bytes, line..<end)
            let isBlank = bytes[line..<end].allSatisfy { $0 == 0x20 || $0 == 0x09 || $0 == 0x0D }
            let isIndented = bytes[line] == 0x09 || bytes[line..<end].starts(with: [0x20, 0x20, 0x20, 0x20])
            if !isBlank, !isIndented { isInList = startsListItem(bytes, line..<end) || (isInList && bytes[line] == 0x20) }
            defer { if !isIndented || isBlank || !followsBlank { followsBlank = isBlank } }
            if let open = fence {
                blank(&masked, line..<end)
                if let marker, marker.mark == open.mark, marker.length >= open.length, marker.isBare { fence = nil }
                paragraph = end + 1
            } else if let marker, marker.canOpen {
                maskSpans(&masked, paragraph..<line)
                blank(&masked, line..<end)
                fence = (marker.mark, marker.length)
                paragraph = end + 1
            } else if isBlank || (isIndented && followsBlank && !isInList) {
                maskSpans(&masked, paragraph..<line)
                if !isBlank { blank(&masked, line..<end) }
                paragraph = end + 1
            }
            line = end + 1
        }
        if paragraph < bytes.count { maskSpans(&masked, paragraph..<bytes.count) }
        return masked
    }

    private static func blank(_ bytes: inout [UInt8], _ range: Range<Int>) {
        for index in range { bytes[index] = 0 }
    }

    /// Code spans of one paragraph. A run of backticks without a partner is text, and is looked for only once per length.
    private static func maskSpans(_ bytes: inout [UInt8], _ range: Range<Int>) {
        guard range.lowerBound < range.upperBound else { return }
        var unmatched = Set<Int>()
        var index = range.lowerBound
        while index < range.upperBound {
            if bytes[index] == 0x5C { index += 2; continue }
            guard bytes[index] == 0x60 else { index += 1; continue }
            let length = run(of: 0x60, in: bytes, from: index, to: range.upperBound)
            let start = index + length
            index = start
            guard !unmatched.contains(length) else { continue }
            var search = start
            var close: Int?
            while search < range.upperBound {
                guard bytes[search] == 0x60 else { search += 1; continue }
                let other = run(of: 0x60, in: bytes, from: search, to: range.upperBound)
                if other == length { close = search; break }
                search += other
            }
            guard let close else { unmatched.insert(length); continue }
            blank(&bytes, start..<close)
            index = close + length
        }
    }

    private static func run(of byte: UInt8, in bytes: [UInt8], from start: Int, to end: Int) -> Int {
        var length = 0
        while start + length < end, bytes[start + length] == byte { length += 1 }
        return length
    }

    private static func startsListItem(_ bytes: [UInt8], _ line: Range<Int>) -> Bool {
        var index = line.lowerBound
        while index < line.upperBound, bytes[index] == 0x20 { index += 1 }
        let start = index
        while index < line.upperBound, (0x30...0x39).contains(bytes[index]) { index += 1 }
        guard index + 1 < line.upperBound, bytes[index + 1] == 0x20 else { return false }
        return index > start ? [0x2E, 0x29].contains(bytes[index]) : [0x2D, 0x2A, 0x2B].contains(bytes[index])
    }

    private struct FenceMarker {
        let mark: UInt8
        let length: Int
        /// Nothing but spaces follows, as in a closing line.
        let isBare: Bool
        let canOpen: Bool
    }

    /// The fence of a line, also behind quote and list markers.
    private static func fenceMarker(_ bytes: [UInt8], _ line: Range<Int>) -> FenceMarker? {
        var index = line.lowerBound
        func skipSpaces() { while index < line.upperBound, bytes[index] == 0x20 || bytes[index] == 0x09 { index += 1 } }
        while true {
            skipSpaces()
            guard index < line.upperBound else { return nil }
            var next = index
            while next < line.upperBound, (0x30...0x39).contains(bytes[next]), next - index < 9 { next += 1 }
            let isNumber = next > index && next < line.upperBound && (bytes[next] == 0x2E || bytes[next] == 0x29)
            let isBullet = [0x2D, 0x2A, 0x2B].contains(bytes[index])
            if bytes[index] == 0x3E {
                index += 1
            } else if isNumber || isBullet, (isNumber ? next : index) + 1 < line.upperBound, bytes[(isNumber ? next : index) + 1] == 0x20 {
                index = (isNumber ? next : index) + 1
            } else {
                break
            }
        }
        let mark = bytes[index]
        guard mark == 0x60 || mark == 0x7E else { return nil }
        let length = run(of: mark, in: bytes, from: index, to: line.upperBound)
        guard length >= 3 else { return nil }
        let rest = bytes[(index + length)..<line.upperBound]
        let isBare = rest.allSatisfy { $0 == 0x20 || $0 == 0x09 || $0 == 0x0D }
        return FenceMarker(mark: mark, length: length, isBare: isBare, canOpen: mark == 0x7E || !rest.contains(0x60))
    }
}
