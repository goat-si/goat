import Foundation

/// Linear-time HTML tag and event-attribute stripper without ICU regex backtracking.
enum LiveHtmlTagStripper {
    private static func isWord(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .decimalNumber, .connectorPunctuation, .nonspacingMark, .spacingMark, .enclosingMark: return true
        default: return scalar.properties.isAlphabetic || scalar == "\u{200C}" || scalar == "\u{200D}"
        }
    }

    static func isSpace(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.isWhitespace }

    private static func isBoundary(_ scalars: [Unicode.Scalar], at position: Int) -> Bool {
        func isIgnored(_ s: Unicode.Scalar) -> Bool { s.properties.isGraphemeExtend || s.properties.generalCategory == .format }
        var hereIsWord = false
        if position < scalars.count {
            if isIgnored(scalars[position]) { return false }
            hereIsWord = isWord(scalars[position])
        }
        var previous = position - 1
        while previous >= 0, isIgnored(scalars[previous]) { previous -= 1 }
        return hereIsWord != (previous >= 0 && isWord(scalars[previous]))
    }

    private static func folds(_ scalar: Unicode.Scalar, to expected: Unicode.Scalar) -> Bool {
        if scalar == expected { return true }
        switch scalar {
        case "\u{17F}": return expected == "s"
        case "\u{212A}": return expected == "k"
        default: return scalar.isASCII && ("A"..."Z").contains(scalar) && Unicode.Scalar(scalar.value + 32) == expected
        }
    }

    private static func matches(_ scalars: [Unicode.Scalar], _ literal: [Unicode.Scalar], at index: Int) -> Bool {
        guard index + literal.count <= scalars.count else { return false }
        for offset in literal.indices where !folds(scalars[index + offset], to: literal[offset]) { return false }
        return true
    }

    private static func removing(_ ranges: [Range<Int>], from scalars: [Unicode.Scalar]) -> String {
        guard !ranges.isEmpty else { return String(String.UnicodeScalarView(scalars)) }
        var view = String.UnicodeScalarView(), cursor = 0
        for range in ranges { view.append(contentsOf: scalars[cursor..<range.lowerBound]); cursor = range.upperBound }
        view.append(contentsOf: scalars[cursor...])
        return String(view)
    }

    private static func tagName(_ scalars: [Unicode.Scalar], _ name: [Unicode.Scalar], at index: Int) -> Int? {
        guard scalars[index] == "<", matches(scalars, name, at: index + 1) else { return nil }
        let end = index + 1 + name.count
        return isBoundary(scalars, at: end) ? end : nil
    }

    private static func nextIndex(of target: Unicode.Scalar, in scalars: [Unicode.Scalar], from start: Int, counter: inout MarkdownScanCounter) -> Int? {
        var index = start
        while index < scalars.count {
            counter.steps += 1
            if scalars[index] == target { return index }
            index += 1
        }
        return nil
    }

    static func removeTags(_ text: String, name: String, attribute: String? = nil, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars), name = Array(name.lowercased().unicodeScalars)
        let attribute = attribute.map { Array($0.lowercased().unicodeScalars) }
        var removed: [Range<Int>] = [], index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, name, at: index) else { index += 1; continue }
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            var matched = attribute == nil
            if let attribute {
                var pos = nameEnd
                while !matched, pos + attribute.count <= close {
                    counter.steps += 1
                    matched = matches(scalars, attribute, at: pos) && isBoundary(scalars, at: pos) && isBoundary(scalars, at: pos + attribute.count)
                    pos += 1
                }
            }
            if matched { removed.append(index..<(close + 1)) }
            index = close + 1
        }
        return removing(removed, from: scalars)
    }

    static func removeElements(_ text: String, name: String, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars), nameScalars = Array(name.lowercased().unicodeScalars)
        let closing = Array("</".unicodeScalars) + nameScalars + [">"]
        var removed: [Range<Int>] = [], index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, nameScalars, at: index) else { index += 1; continue }
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            var end = close + 1, found = false
            while end + closing.count <= scalars.count {
                counter.steps += 1
                if matches(scalars, closing, at: end) { found = true; break }
                end += 1
            }
            guard found else { break }
            removed.append(index..<(end + closing.count))
            index = end + closing.count
        }
        return removing(removed, from: scalars)
    }

    static func removeSelfClosing(_ text: String, name: String, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars), nameScalars = Array(name.lowercased().unicodeScalars)
        var removed: [Range<Int>] = [], index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, nameScalars, at: index) else { index += 1; continue }
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            if close - 1 >= nameEnd, scalars[close - 1] == "/" { removed.append(index..<(close + 1)) }
            index = close + 1
        }
        return removing(removed, from: scalars)
    }

    static func removeEventAttributes(_ text: String, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars)
        func isLetter(_ s: Unicode.Scalar) -> Bool { ("a"..."z").contains(s) || ("A"..."Z").contains(s) || s == "\u{17F}" || s == "\u{212A}" }
        var removed: [Range<Int>] = [], noDoubleQuoteFrom = Int.max, noSingleQuoteFrom = Int.max, index = 0
        while index < scalars.count {
            counter.steps += 1
            guard isSpace(scalars[index]) else { index += 1; continue }
            let runStart = index; var pos = index
            while pos < scalars.count, isSpace(scalars[pos]) { pos += 1; counter.steps += 1 }
            let runEnd = pos; var end: Int?
            if pos + 2 < scalars.count, folds(scalars[pos], to: "o"), folds(scalars[pos + 1], to: "n"), isLetter(scalars[pos + 2]) {
                pos += 2
                while pos < scalars.count, isLetter(scalars[pos]) { pos += 1; counter.steps += 1 }
                while pos < scalars.count, isSpace(scalars[pos]) { pos += 1; counter.steps += 1 }
                if pos < scalars.count, scalars[pos] == "=" {
                    pos += 1
                    while pos < scalars.count, isSpace(scalars[pos]) { pos += 1; counter.steps += 1 }
                    if pos < scalars.count {
                        let first = scalars[pos]
                        if first == "\"" || first == "'" {
                            let limit = first == "\"" ? noDoubleQuoteFrom : noSingleQuoteFrom
                            if pos + 1 < limit, let close = nextIndex(of: first, in: scalars, from: pos + 1, counter: &counter) { end = close + 1 }
                            else if first == "\"" { noDoubleQuoteFrom = min(noDoubleQuoteFrom, pos + 1) }
                            else { noSingleQuoteFrom = min(noSingleQuoteFrom, pos + 1) }
                        }
                        if end == nil {
                            var valueEnd = pos
                            while valueEnd < scalars.count, !isSpace(scalars[valueEnd]), scalars[valueEnd] != ">" { valueEnd += 1; counter.steps += 1 }
                            if valueEnd > pos { end = valueEnd }
                        }
                    }
                }
            }
            if let end { removed.append(runStart..<end); index = end } else { index = runEnd }
        }
        return removing(removed, from: scalars)
    }
}
