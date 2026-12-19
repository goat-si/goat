import Foundation

/// The live-html sanitizer's tag and attribute strips without ICU backtracking. Each was a global, case-insensitive,
/// dot-all regex replacement that retried from every '<' or every whitespace character and was quadratic on reply text
/// (a fragment may be 256 KiB): \s+on[a-z]+... took 15 s on 20,000 spaces. Each scan here removes exactly what its pattern
/// matched, leftmost and non-overlapping, with ICU's rules: \w and \b as ICU defines them, \s as the White_Space property, and
/// case-insensitive letters that also accept U+017F (s) and U+212A (k), which fold to them. A scan resumes past every match
/// and past every point where an attempt failed, and stops once no later attempt can succeed.
enum LiveHtmlTagStripper {
    private static func isWord(_ scalar: Unicode.Scalar) -> Bool {
        let properties = scalar.properties
        switch properties.generalCategory {
        case .decimalNumber, .connectorPunctuation, .nonspacingMark, .spacingMark, .enclosingMark: return true
        default: return properties.isAlphabetic || scalar == "\u{200C}" || scalar == "\u{200D}"
        }
    }

    /// ICU's \s: the Unicode White_Space property (U+0085 and U+000B included).
    static func isSpace(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.isWhitespace }

    /// ICU's default \b (rematch.cpp isWordBoundary): never before a Grapheme_Extend or format (Cf) character, and
    /// otherwise a change between the character here and the last earlier one that is neither.
    private static func isBoundary(_ scalars: [Unicode.Scalar], at position: Int) -> Bool {
        func isIgnored(_ scalar: Unicode.Scalar) -> Bool {
            scalar.properties.isGraphemeExtend || scalar.properties.generalCategory == .format
        }
        var hereIsWord = false
        if position < scalars.count {
            if isIgnored(scalars[position]) { return false }
            hereIsWord = isWord(scalars[position])
        }
        var previous = position - 1
        while previous >= 0, isIgnored(scalars[previous]) { previous -= 1 }
        let previousIsWord = previous >= 0 && isWord(scalars[previous])
        return hereIsWord != previousIsWord
    }

    /// One scalar compared with an ASCII letter or character under ICU case-insensitive matching.
    private static func folds(_ scalar: Unicode.Scalar, to expected: Unicode.Scalar) -> Bool {
        if scalar == expected { return true }
        switch scalar {
        case "\u{17F}": return expected == "s"
        case "\u{212A}": return expected == "k"
        default:
            guard scalar.isASCII, ("A"..."Z").contains(scalar) else { return false }
            return Unicode.Scalar(scalar.value + 32) == expected
        }
    }

    private static func matches(_ scalars: [Unicode.Scalar], _ literal: [Unicode.Scalar], at index: Int) -> Bool {
        guard index + literal.count <= scalars.count else { return false }
        for offset in literal.indices where !folds(scalars[index + offset], to: literal[offset]) { return false }
        return true
    }

    private static func string(_ scalars: ArraySlice<Unicode.Scalar>) -> String {
        var view = String.UnicodeScalarView()
        view.append(contentsOf: scalars)
        return String(view)
    }

    /// Removes the given ranges (sorted, disjoint) from the text.
    private static func removing(_ ranges: [Range<Int>], from scalars: [Unicode.Scalar]) -> String {
        guard !ranges.isEmpty else { return string(scalars[...]) }
        var view = String.UnicodeScalarView()
        var cursor = 0
        for range in ranges {
            view.append(contentsOf: scalars[cursor..<range.lowerBound])
            cursor = range.upperBound
        }
        view.append(contentsOf: scalars[cursor...])
        return String(view)
    }

    /// The opening tag at \`index\`: "<" + name (any case) + a word boundary; returns where the name ends.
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

    /// (?is)<name\b[^>]*> , and with \`attribute\` (?is)<name\b[^>]*\battribute\b[^>]*> .
    static func removeTags(_ text: String, name: String, attribute: String? = nil, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars), name = Array(name.lowercased().unicodeScalars)
        let attribute = attribute.map { Array($0.lowercased().unicodeScalars) }
        var removed: [Range<Int>] = []
        var index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, name, at: index) else { index += 1; continue }
            // The tag ends at the first '>'; with none left, no later opener can match either.
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            var matched = attribute == nil
            if let attribute {
                var position = nameEnd
                while !matched, position + attribute.count <= close {
                    counter.steps += 1
                    // The boundaries are checked only after the literal matches, so a run of ignored characters is
                    // walked back over once per occurrence.
                    matched = matches(scalars, attribute, at: position) && isBoundary(scalars, at: position)
                        && isBoundary(scalars, at: position + attribute.count)
                    position += 1
                }
            }
            if matched {
                removed.append(index..<(close + 1))
                index = close + 1
            } else {
                // Every opener before this tag's '>' ends at the same '>' and fails the same way.
                index = close + 1
            }
        }
        return removing(removed, from: scalars)
    }

    /// (?is)<name\b[^>]*>.*?</name> : the opening tag, then everything up to the first closing tag after it.
    static func removeElements(_ text: String, name: String, counter: inout MarkdownScanCounter) -> String {
        // folds(_:to:) compares with a lowercase literal ("foreignObject" has a capital).
        let scalars = Array(text.unicodeScalars), nameScalars = Array(name.lowercased().unicodeScalars)
        let closing = Array("</".unicodeScalars) + nameScalars + [">"]
        var removed: [Range<Int>] = []
        var index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, nameScalars, at: index) else { index += 1; continue }
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            var end = close + 1
            var found = false
            while end + closing.count <= scalars.count {
                counter.steps += 1
                if matches(scalars, closing, at: end) { found = true; break }
                end += 1
            }
            // No closing tag after this point: no later opener can match either.
            guard found else { break }
            removed.append(index..<(end + closing.count))
            index = end + closing.count
        }
        return removing(removed, from: scalars)
    }

    /// (?is)<name\b[^>]*/> : the opening tag whose first '>' follows a '/'.
    static func removeSelfClosing(_ text: String, name: String, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars), nameScalars = Array(name.lowercased().unicodeScalars)
        var removed: [Range<Int>] = []
        var index = 0
        while index < scalars.count {
            counter.steps += 1
            guard let nameEnd = tagName(scalars, nameScalars, at: index) else { index += 1; continue }
            guard let close = nextIndex(of: ">", in: scalars, from: nameEnd, counter: &counter) else { break }
            if close - 1 >= nameEnd, scalars[close - 1] == "/" { removed.append(index..<(close + 1)) }
            index = close + 1
        }
        return removing(removed, from: scalars)
    }

    /// (?is)\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+) : an event handler attribute with the whitespace before it.
    static func removeEventAttributes(_ text: String, counter: inout MarkdownScanCounter) -> String {
        let scalars = Array(text.unicodeScalars)
        func isLetter(_ scalar: Unicode.Scalar) -> Bool {
            ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar) || scalar == "\u{17F}" || scalar == "\u{212A}"
        }
        var removed: [Range<Int>] = []
        var noDoubleQuoteFrom = Int.max, noSingleQuoteFrom = Int.max
        var index = 0
        while index < scalars.count {
            counter.steps += 1
            guard isSpace(scalars[index]) else { index += 1; continue }
            // Any start inside this run of whitespace reaches the same characters after it.
            let runStart = index
            var position = index
            while position < scalars.count, isSpace(scalars[position]) { position += 1; counter.steps += 1 }
            let runEnd = position
            var end: Int?
            if position + 2 < scalars.count, folds(scalars[position], to: "o"), folds(scalars[position + 1], to: "n"), isLetter(scalars[position + 2]) {
                position += 2
                while position < scalars.count, isLetter(scalars[position]) { position += 1; counter.steps += 1 }
                while position < scalars.count, isSpace(scalars[position]) { position += 1; counter.steps += 1 }
                if position < scalars.count, scalars[position] == "=" {
                    position += 1
                    while position < scalars.count, isSpace(scalars[position]) { position += 1; counter.steps += 1 }
                    if position < scalars.count {
                        let first = scalars[position]
                        if first == "\"" || first == "'" {
                            let limit = first == "\"" ? noDoubleQuoteFrom : noSingleQuoteFrom
                            if position + 1 < limit, let close = nextIndex(of: first, in: scalars, from: position + 1, counter: &counter) {
                                end = close + 1
                            } else if first == "\"" { noDoubleQuoteFrom = min(noDoubleQuoteFrom, position + 1) }
                            else { noSingleQuoteFrom = min(noSingleQuoteFrom, position + 1) }
                        }
                        if end == nil {
                            var valueEnd = position
                            while valueEnd < scalars.count, !isSpace(scalars[valueEnd]), scalars[valueEnd] != ">" { valueEnd += 1; counter.steps += 1 }
                            if valueEnd > position { end = valueEnd }
                        }
                    }
                }
            }
            if let end {
                removed.append(runStart..<end)
                index = end
            } else {
                index = runEnd
            }
        }
        return removing(removed, from: scalars)
    }
}

