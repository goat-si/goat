import Foundation
/// Case folding, word breaks and token scores shared with RN paletteSearch.ts.
enum ThreadsSearchRankingText {
    struct Field {
        var text: String
        var wordStarts: [Bool]
    }
    struct WeightedField {
        var value: String
        var weight: Double
        var context: Bool = false
        var midWord: Bool = false
    }
    struct FieldsMatch {
        var quality: Double
        var wholeWords: Bool
        var strong: Bool
        var titleMatched: Bool
    }
    private static let filler: Set<String> = ["a", "an", "and", "for", "in", "of", "on", "the", "to", "with"]
    static func foldQuery(_ query: String) -> String {
        let stripped = stripWrappingQuotes(query)
        let nfc = (stripped as NSString).precomposedStringWithCanonicalMapping
        let folded = foldInPlace(nfc)
        return folded.split(whereSeparator: isSpace).map(String.init).joined(separator: " ")
    }
    static func match(query: String, fields: [WeightedField], typos: Bool) -> FieldsMatch? {
        if query.isEmpty { return nil }
        let tokens = query.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
        if tokens.isEmpty { return nil }
        let fillerOptional = tokens.contains { !filler.contains($0) }
        let prepared: [Field?] = fields.map { $0.value.isEmpty ? nil : prepare($0.value) }
        let primary = prepared.first.flatMap { $0 }
        var total = 0.0
        var counted = 0
        var notWhole = false
        var strong = true
        var titleMatched = false
        for token in tokens {
            var best = 0.0
            var atWordStart = false
            var tokenTitle = false
            for (index, weighted) in fields.enumerated() {
                guard let field = prepared[index] else { continue }
                if best >= weighted.weight && index != 0 && atWordStart { continue }
                guard let hit = matchToken(
                    field, token, typos: typos, isPrimary: index == 0, midWord: weighted.midWord
                ) else { continue }
                if index == 0 { tokenTitle = true }
                if hit >= 0.7 && !weighted.context { atWordStart = true }
                let weightedScore = hit * weighted.weight
                if weightedScore > best { best = weightedScore }
            }
            if best == 0 {
                if fillerOptional && filler.contains(token) { continue }
                return nil
            }
            strong = strong && atWordStart
            if tokenTitle { titleMatched = true }
            total += best
            counted += 1
            if filler.contains(token) {
                if !fillerOptional { notWhole = true }
            } else if jsLen(token) < 3 || best < 1 {
                notWhole = true
            }
        }
        guard counted > 0 else { return nil }
        var quality = total / Double(counted)
        if let primary {
            if literalEqual(primary.text, query) {
                quality += 0.5
            } else if tokens.count > 1 && literalContains(primary.text, query) {
                quality += 0.25
            }
        }
        return FieldsMatch(quality: quality, wholeWords: !notWhole, strong: strong, titleMatched: titleMatched)
    }
    private static func foldInPlace(_ text: String) -> String {
        let source = text as NSString
        let out = NSMutableString()
        var index = 0
        while index < source.length {
            let unit = source.character(at: index)
            let surrogate = unit >= 0xD800 && unit <= 0xDFFF
            if unit >= 0x80 && !surrogate {
                let piece = source.substring(with: NSRange(location: index, length: 1))
                let folded = foldCharacter(piece)
                if jsLen(folded) == 1 {
                    out.append(folded)
                    index += 1
                    continue
                }
            }
            out.append(source.substring(with: NSRange(location: index, length: 1)))
            index += 1
        }
        return (out as String).lowercased()
    }
    private static func foldCharacter(_ character: String) -> String {
        let nfkd = (character as NSString).decomposedStringWithCompatibilityMapping
        var stripped = ""
        stripped.unicodeScalars.reserveCapacity(nfkd.unicodeScalars.count)
        for scalar in nfkd.unicodeScalars where !isMark(scalar) {
            stripped.unicodeScalars.append(scalar)
        }
        var lower = stripped.lowercased()
        if lower == "ς" { lower = "σ" }
        lower = lower.replacingOccurrences(of: "\u{2018}", with: "'")
        lower = lower.replacingOccurrences(of: "\u{2019}", with: "'")
        return lower
    }
    private static func stripWrappingQuotes(_ text: String) -> String {
        var chars = Array(text)
        var lead = 0
        while lead < chars.count && isSpace(chars[lead]) { lead += 1 }
        var quotes = lead
        while quotes < chars.count && isWrappingQuote(chars[quotes]) { quotes += 1 }
        if quotes > lead { chars.removeFirst(quotes) }
        var end = chars.count
        while end > 0 && isSpace(chars[end - 1]) { end -= 1 }
        var quoteEnd = end
        while quoteEnd > 0 && isWrappingQuote(chars[quoteEnd - 1]) { quoteEnd -= 1 }
        if quoteEnd < end { chars.removeLast(chars.count - quoteEnd) }
        return String(chars)
    }
    private static func isWrappingQuote(_ character: Character) -> Bool {
        switch character {
        case "\"", "'", "\u{0060}", "\u{201C}", "\u{201D}", "\u{2018}", "\u{2019}": return true
        default: return false
        }
    }
    private static func isSpace(_ character: Character) -> Bool {
        character.isWhitespace || character.isNewline
    }
    private static func prepare(_ source: String) -> Field {
        let folded = foldInPlace(source)
        let text = folded as NSString
        var starts = Array(repeating: false, count: text.length)
        let points = codePoints(source)
        if jsLen(source) == text.length {
            for index in points.indices {
                let before = index > 1 ? points[index - 2].scalar : nil
                let previous = index > 0 ? points[index - 1].scalar : nil
                let next = index + 1 < points.count ? points[index + 1].scalar : nil
                let point = points[index]
                if isWordStart(before, previous, point.scalar, next), point.utf16 < starts.count {
                    starts[point.utf16] = true
                }
            }
        }
        return Field(text: folded, wordStarts: starts)
    }
    private struct Point {
        var scalar: Unicode.Scalar
        var utf16: Int
    }
    private static func codePoints(_ text: String) -> [Point] {
        let ns = text as NSString
        var points: [Point] = []
        var index = 0
        while index < ns.length {
            let unit = ns.character(at: index)
            if unit >= 0xD800 && unit <= 0xDBFF, index + 1 < ns.length {
                let low = ns.character(at: index + 1)
                if low >= 0xDC00 && low <= 0xDFFF {
                    let value = 0x10000 + ((Int(unit) - 0xD800) << 10) + (Int(low) - 0xDC00)
                    if let scalar = Unicode.Scalar(value) {
                        points.append(Point(scalar: scalar, utf16: index))
                    }
                    index += 2
                    continue
                }
            }
            if let scalar = Unicode.Scalar(unit) {
                points.append(Point(scalar: scalar, utf16: index))
            }
            index += 1
        }
        return points
    }
    private static func isWordStart(
        _ before: Unicode.Scalar?,
        _ previous: Unicode.Scalar?,
        _ character: Unicode.Scalar,
        _ next: Unicode.Scalar?
    ) -> Bool {
        let afterApostrophe = previous.map(isApostrophe) == true && before.map(isAlnum) == true
        guard isAlnum(character) || isSymbol(character), !afterApostrophe else { return false }
        guard let previous else { return true }
        if !isAlnum(previous) { return true }
        if isLower(previous) && isUpper(character) { return true }
        if isUpper(previous) && isUpper(character) && next.map(isLower) == true { return true }
        if isNumber(previous) != isNumber(character) { return true }
        return isCJK(character)
    }
    private static func matchToken(
        _ field: Field,
        _ token: String,
        typos: Bool,
        isPrimary: Bool,
        midWord: Bool
    ) -> Double? {
        let tokenNS = token as NSString
        if tokenNS.length == 0 { return nil }
        let text = field.text as NSString
        var best: Double?
        let ownBoundary = !unitIsAlnum(tokenNS.character(at: 0)) && !unitIsSymbol(tokenNS.character(at: 0))
        var from = 0
        while let index = indexOf(text, token, from) {
            let boundary = (index < field.wordStarts.count && field.wordStarts[index]) || ownBoundary
            if boundary {
                let end = index + tokenNS.length
                let whole = end >= text.length
                    || (end < field.wordStarts.count && field.wordStarts[end])
                    || !unitIsAlnum(text.character(at: end))
                var runEnd = end
                while runEnd < text.length && unitIsAlnum(text.character(at: runEnd)) { runEnd += 1 }
                let score = whole ? 1.0 : 0.7 + (0.2 * Double(tokenNS.length)) / Double(runEnd - index)
                if best == nil || score > (best ?? 0) { best = score }
                if score == 1 { return best }
            } else if midWord && tokenNS.length >= 4 && best == nil {
                best = 0.3
            }
            from = index + 1
        }
        if (best == nil || (best ?? 0) <= 0.3) && isPrimary && joined(field, token) { return 0.6 }
        if let best, best > 0.3 { return best }
        if !typos || tokenNS.length < 3 || !containsLetter(token) { return best }
        return typo(field, token) ? 0.45 : best
    }
    private static func joined(_ field: Field, _ token: String) -> Bool {
        let text = field.text as NSString
        let tokenNS = token as NSString
        if tokenNS.length == 0 || text.length == 0 { return false }
        let first = tokenNS.substring(with: NSRange(location: 0, length: 1))
        let origin = field.wordStarts.firstIndex(of: true) ?? -1
        var from = 0
        while let start = indexOf(text, first, from) {
            from = start + 1
            guard start < field.wordStarts.count, field.wordStarts[start] else { continue }
            var runs: [(Int, Int)] = []
            var at = start
            var rest = 0
            var broken = false
            while rest < tokenNS.length && at < text.length {
                let end = wordEnd(field, at)
                let restLen = tokenNS.length - rest
                let wordLen = end - at
                if restLen <= wordLen && same(text, at, tokenNS, rest, restLen) {
                    runs.append((at, at + restLen))
                    rest = tokenNS.length
                } else if wordLen > 0 && same(tokenNS, rest, text, at, wordLen) {
                    runs.append((at, end))
                    rest += wordLen
                    at = end
                    while at < text.length && (at >= field.wordStarts.count || !field.wordStarts[at]) { at += 1 }
                } else {
                    broken = true
                    break
                }
            }
            guard !broken, rest == tokenNS.length, runs.count >= 2 else { continue }
            let last = runs[runs.count - 1]
            let earlierLong = runs.dropLast().allSatisfy { $0.1 - $0.0 >= 3 }
            if last.1 == wordEnd(field, last.0) || last.1 - last.0 >= 3 || start == origin || earlierLong {
                return true
            }
        }
        return false
    }
    private static func wordEnd(_ field: Field, _ index: Int) -> Int {
        let text = field.text as NSString
        var end = index + 1
        while end < text.length
            && (end >= field.wordStarts.count || !field.wordStarts[end])
            && unitIsAlnum(text.character(at: end)) {
            end += 1
        }
        return end
    }
    private static func withinOneEdit(_ left: String, _ right: String, swapOnly: Bool) -> Bool {
        let lft = left as NSString
        let rgt = right as NSString
        if abs(lft.length - rgt.length) > (swapOnly ? 0 : 1) { return false }
        var index = 0
        while index < lft.length && index < rgt.length && lft.character(at: index) == rgt.character(at: index) {
            index += 1
        }
        let restL = slice(lft, index)
        let restR = slice(rgt, index)
        let ln = restL as NSString
        let rn = restR as NSString
        let swapped = ln.length > 1 && rn.length > 1
            && ln.character(at: 0) == rn.character(at: 1)
            && ln.character(at: 1) == rn.character(at: 0)
            && slice(ln, 2) == slice(rn, 2)
        if swapOnly { return swapped }
        return swapped || restL == restR || slice(ln, 1) == slice(rn, 1) || slice(ln, 1) == restR || restL == slice(rn, 1)
    }
    private static func typo(_ field: Field, _ token: String) -> Bool {
        let text = field.text as NSString
        let tokenNS = token as NSString
        let short = tokenNS.length <= 4
        let lengths = short
            ? [tokenNS.length, tokenNS.length + 1]
            : [tokenNS.length, tokenNS.length - 1, tokenNS.length + 1]
        var index = 0
        while index < text.length {
            if index < field.wordStarts.count && field.wordStarts[index] {
                let first = text.character(at: index)
                let kept = first == tokenNS.character(at: 0)
                    || (tokenNS.length > 3
                        && first == tokenNS.character(at: 1)
                        && index + 1 < text.length
                        && text.character(at: index + 1) == tokenNS.character(at: 0))
                if kept {
                    var runEnd = index + 1
                    while runEnd < text.length && unitIsAlnum(text.character(at: runEnd)) { runEnd += 1 }
                    let word = text.substring(with: NSRange(location: index, length: runEnd - index))
                    for length in lengths where length <= runEnd - index {
                        let prefix = (word as NSString).substring(to: length)
                        if withinOneEdit(token, prefix, swapOnly: short && length == tokenNS.length) { return true }
                    }
                }
            }
            index += 1
        }
        return false
    }
    private static func indexOf(_ hay: NSString, _ needle: String, _ from: Int) -> Int? {
        if needle.isEmpty || from >= hay.length { return nil }
        let range = hay.range(of: needle, options: .literal, range: NSRange(location: from, length: hay.length - from))
        return range.location == NSNotFound ? nil : range.location
    }
    private static func same(_ a: NSString, _ aAt: Int, _ b: NSString, _ bAt: Int, _ length: Int) -> Bool {
        if length <= 0 { return length == 0 }
        if aAt < 0 || bAt < 0 || aAt + length > a.length || bAt + length > b.length { return false }
        let left = a.substring(with: NSRange(location: aAt, length: length))
        let right = b.substring(with: NSRange(location: bAt, length: length))
        return (left as NSString).compare(right, options: .literal) == .orderedSame
    }
    private static func slice(_ text: NSString, _ from: Int) -> String {
        if from <= 0 { return text as String }
        if from >= text.length { return "" }
        return text.substring(from: from)
    }
    private static func literalEqual(_ left: String, _ right: String) -> Bool {
        (left as NSString).compare(right, options: .literal) == .orderedSame
    }
    private static func literalContains(_ hay: String, _ needle: String) -> Bool {
        (hay as NSString).range(of: needle, options: .literal).location != NSNotFound
    }
    private static func containsLetter(_ text: String) -> Bool {
        let ns = text as NSString
        for index in 0..<ns.length {
            if let scalar = Unicode.Scalar(ns.character(at: index)), isLetter(scalar) { return true }
        }
        return false
    }
    private static func jsLen(_ text: String) -> Int { (text as NSString).length }
    private static func unitIsAlnum(_ unit: unichar) -> Bool {
        guard let scalar = Unicode.Scalar(unit) else { return false }
        return isAlnum(scalar)
    }
    private static func unitIsSymbol(_ unit: unichar) -> Bool {
        guard let scalar = Unicode.Scalar(unit) else { return false }
        return isSymbol(scalar)
    }
    private static func isLetter(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter: return true
        default: return false
        }
    }
    private static func isNumber(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .decimalNumber, .letterNumber, .otherNumber: return true
        default: return false
        }
    }
    private static func isAlnum(_ scalar: Unicode.Scalar) -> Bool { isLetter(scalar) || isNumber(scalar) }
    private static func isLower(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.generalCategory == .lowercaseLetter }
    private static func isUpper(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.generalCategory == .uppercaseLetter }
    private static func isSymbol(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.generalCategory == .otherSymbol }
    private static func isMark(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .nonspacingMark, .spacingMark, .enclosingMark: return true
        default: return false
        }
    }
    private static func isApostrophe(_ scalar: Unicode.Scalar) -> Bool { scalar == "'" || scalar == "\u{2019}" }
    private static func isCJK(_ scalar: Unicode.Scalar) -> Bool {
        let code = scalar.value
        return (code >= 0x3040 && code <= 0x30FF)
            || (code >= 0x3400 && code <= 0x4DBF)
            || (code >= 0x4E00 && code <= 0x9FFF)
            || (code >= 0xF900 && code <= 0xFAFF)
    }
}
