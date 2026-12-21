import Foundation

extension InlineMarkdownParser {

    /// Strips matching outer emphasis delimiters from a Markdown link label (`[**bold**](url)` -> `("bold", true)`)
    /// so raw `**` / `__` / `***` markers never leak into rendered link text while preserving bold weight.
    static func stripOuterEmphasisDelimiters(from raw: String) -> (label: String, isBold: Bool) {
        var current = raw
        var isBold = false
        for marker in ["***", "**", "__", "~~"] {
            while current.count > marker.count * 2,
                  current.hasPrefix(marker),
                  current.hasSuffix(marker)
            {
                let inner = String(current.dropFirst(marker.count).dropLast(marker.count))
                guard inner.first != " ", inner.last != " ", !inner.isEmpty else { break }
                if marker == "***" || marker == "**" || marker == "__" {
                    isBold = true
                }
                current = inner
            }
        }
        return (current, isBold)
    }

    static func isEscapablePunctuation(_ ch: Character) -> Bool {
        switch ch {
        case "\\", "`", "*", "_", "{", "}", "[", "]", "(", ")", "#", "+", "-", ".", "!", "~", "|", "$":
            return true
        default:
            return false
        }
    }

    static func isAlphanumeric(_ ch: Character) -> Bool {
        ch.isLetter || ch.isNumber
    }

    static func isASCIIAlphanumeric(_ ch: Character) -> Bool {
        ch.isASCII && (ch.isLetter || ch.isNumber)
    }

    static func isASCIIDigit(_ ch: Character) -> Bool {
        ch.isASCII && ch.isNumber
    }

    /// True for Hangul, CJK Ideographs, Hiragana/Katakana, and fullwidth forms (`P1-01`).
    static func isHangulOrCJK(_ ch: Character) -> Bool {
        guard let scalar = ch.unicodeScalars.first else { return false }
        let v = scalar.value
        return (0x1100...0x11FF).contains(v)
            || (0x3000...0x30FF).contains(v)
            || (0x3130...0x318F).contains(v)
            || (0x4E00...0x9FFF).contains(v)
            || (0xAC00...0xD7AF).contains(v)
            || (0xFF00...0xFFEF).contains(v)
    }

    /// Parses `\(...\)` inline LaTeX math when closed before any blank line.
    static func parseParenInlineMath(in chars: [Character], from start: Int) -> (latex: String, nextIndex: Int)? {
        guard start + 2 < chars.count, chars[start] == "\\", chars[start + 1] == "(" else { return nil }
        var i = start + 2
        while i + 1 < chars.count {
            if chars[i] == "\n", chars[i + 1] == "\n" { return nil }
            if chars[i] == "\\", chars[i + 1] == ")" {
                let content = String(chars[(start + 2)..<i]).trimmingCharacters(in: .whitespacesAndNewlines)
                guard !content.isEmpty else { return nil }
                return (content, i + 2)
            }
            i += 1
        }
        return nil
    }

    /// Currency-safe `$...$` inline LaTeX math (`P0-04`):
    /// - Rejects `$100-$200`, `$10/$20`, `$5 and $10`, `$42.50`, and whitespace-padded `$ x $`.
    /// - Allows Korean particles immediately after closing `$` (e.g. `$x^2 + y^2$은`).
    static func parseDollarInlineMath(in chars: [Character], from start: Int) -> (latex: String, nextIndex: Int)? {
        guard start + 2 < chars.count, chars[start] == "$", chars[start + 1] != "$" else { return nil }
        guard !chars[start + 1].isWhitespace else { return nil }
        var i = start + 1
        while i < chars.count {
            let c = chars[i]
            if c == "\\" {
                i += 2
                continue
            }
            if c == "\n" {
                return nil
            }
            if c == "`" {
                var tickCount = 0
                while i + tickCount < chars.count, chars[i + tickCount] == "`" { tickCount += 1 }
                if let closeCode = findMatchingBackticks(in: chars, from: i + tickCount, count: tickCount) {
                    i = closeCode + tickCount
                    continue
                }
                i += tickCount
                continue
            }
            if c == "$" {
                guard i > start + 1 else { return nil }
                guard !chars[i - 1].isWhitespace else { return nil }
                // Reject currency pairs like `$100-$200` or `$10/$20` where closing `$` is followed by a digit or `$`.
                if i + 1 < chars.count, (isASCIIDigit(chars[i + 1]) || chars[i + 1] == "$") {
                    return nil
                }
                let content = String(chars[(start + 1)..<i])
                guard !isLikelyCurrencyFragment(content) else { return nil }
                return (content, i + 1)
            }
            i += 1
        }
        return nil
    }

    static func isLikelyCurrencyFragment(_ content: String) -> Bool {
        let trimmed = content.trimmingCharacters(in: .whitespaces)
        guard let first = trimmed.first else { return true }
        if isASCIIDigit(first) {
            let hasMathSignal = trimmed.contains { ch in
                ch == "\\" || ch == "^" || ch == "_" || ch == "=" || ch == "<" || ch == ">"
                    || ch == "{" || ch == "}" || ch == "+" || ch == "*"
            }
            if !hasMathSignal {
                return true
            }
        }
        return false
    }

    static func findMatchingBackticks(in chars: [Character], from start: Int, count target: Int) -> Int? {
        var i = start
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0
                while i + run < chars.count, chars[i + run] == "`" {
                    run += 1
                }
                if run == target {
                    return i
                }
                i += run
            } else {
                i += 1
            }
        }
        return nil
    }

    /// O(1) jump past a complete `[label](url)` link using the single-pass `LinkMatches` table so
    /// underscores or markers inside link destinations never close surrounding emphasis and long lines of
    /// unclosed `[` stay strictly linear O(N).
    static func linkEndIndex(
        in chars: [Character],
        from openBracket: Int,
        linkMatches: inout LinkMatches?,
        counter: inout MarkdownScanCounter
    ) -> Int? {
        guard openBracket < chars.count, chars[openBracket] == "[" else { return nil }
        if linkMatches == nil { linkMatches = LinkMatches(chars, counter: &counter) }
        guard let matches = linkMatches,
              let textEnd = matches.textClose[openBracket],
              textEnd > openBracket + 1
        else { return nil }
        let openParen = textEnd + 1
        guard openParen < chars.count,
              chars[openParen] == "(",
              let destinationEnd = matches.destinationClose[openParen],
              destinationEnd > openParen + 1
        else { return nil }
        return destinationEnd + 1
    }

    static func findClosingDelimiter(
        in chars: [Character],
        from start: Int,
        delimiter: [Character],
        linkMatches: inout LinkMatches?,
        counter: inout MarkdownScanCounter
    ) -> Int? {
        let delimCount = delimiter.count
        guard start + delimCount <= chars.count else { return nil }
        var i = start
        while i + delimCount <= chars.count {
            if chars[i] == "\\" {
                i += 2
                continue
            }
            if chars[i] == "`" {
                var tickCount = 0
                while i + tickCount < chars.count, chars[i + tickCount] == "`" { tickCount += 1 }
                if let closeCode = findMatchingBackticks(in: chars, from: i + tickCount, count: tickCount) {
                    i = closeCode + tickCount
                    continue
                }
                i += tickCount
                continue
            }
            if chars[i] == "[", let afterLink = linkEndIndex(in: chars, from: i, linkMatches: &linkMatches, counter: &counter) {
                i = afterLink
                continue
            }
            var matched = true
            for offset in 0..<delimCount {
                if chars[i + offset] != delimiter[offset] {
                    matched = false
                    break
                }
            }
            if matched {
                if delimCount == 2, delimiter[0] == "*", i + 2 < chars.count, chars[i + 2] == "*" {
                    // Only defer closing `**` past a single `*` when `start..<i` contains an unmatched single `*`
                    // (e.g. `**bold *italic***`), leaving `**a****b**` and `**a***b*` untouched.
                    var singleStarCount = 0
                    var scan = start
                    while scan < i {
                        if chars[scan] == "\\" { scan += 2; continue }
                        if chars[scan] == "*" {
                            var run = 0
                            while scan + run < i, chars[scan + run] == "*" { run += 1 }
                            if run == 1 { singleStarCount += 1 }
                            scan += run
                            continue
                        }
                        scan += 1
                    }
                    if singleStarCount % 2 == 1 {
                        var runEnd = i + 2
                        while runEnd < chars.count, chars[runEnd] == "*" { runEnd += 1 }
                        return runEnd - 2
                    }
                }
                return i
            }
            i += 1
        }
        return nil
    }

    static func findSingleItalicClose(
        in chars: [Character],
        from start: Int,
        marker: Character,
        linkMatches: inout LinkMatches?,
        counter: inout MarkdownScanCounter
    ) -> Int? {
        var i = start
        while i < chars.count {
            if chars[i] == "\\" {
                i += 2
                continue
            }
            if chars[i] == "\n" {
                return nil
            }
            if chars[i] == "`" {
                var tickCount = 0
                while i + tickCount < chars.count, chars[i + tickCount] == "`" { tickCount += 1 }
                if let closeCode = findMatchingBackticks(in: chars, from: i + tickCount, count: tickCount) {
                    i = closeCode + tickCount
                    continue
                }
                i += tickCount
                continue
            }
            if chars[i] == "[", let afterLink = linkEndIndex(in: chars, from: i, linkMatches: &linkMatches, counter: &counter) {
                i = afterLink
                continue
            }
            if chars[i] == marker {
                if i + 1 < chars.count, chars[i + 1] == marker {
                    i += 2
                    continue
                }
                return i
            }
            i += 1
        }
        return nil
    }

    /// Where the forward scan from each '[' (link text) and each '(' (link destination) would stop, for a whole line, found
    /// in one pass. The old per-start scans read to the end of the line from every '[' without a match, so a long line of
    /// them was quadratic (iOS parity pass 19 P19G-01). The rules are the scans': a backslash skips the next character,
    /// nesting counts, and a newline (text) or whitespace (destination) ends every scan still open. Every scan that starts
    /// later is aligned with the one pass after its first character, so a nested opener is simply a deeper level. An opener
    /// the pass skips as escaped still starts its own scan when the parser reaches it: it waits at the current level and is
    /// closed by the next close at that level, as its own depth count would be.
    struct LinkMatches {
        let textClose: [Int: Int]
        let destinationClose: [Int: Int]

        init(_ chars: [Character], counter: inout MarkdownScanCounter) {
            textClose = Self.closes(chars, open: "[", close: "]", stops: { $0 == "\n" }, counter: &counter)
            destinationClose = Self.closes(chars, open: "(", close: ")", stops: { $0.isWhitespace || $0 == "\n" }, counter: &counter)
        }

        static func closes(_ chars: [Character], open: Character, close: Character, stops: (Character) -> Bool,
                                   counter: inout MarkdownScanCounter) -> [Int: Int] {
            var found: [Int: Int] = [:]
            var openers: [Int] = []
            var waiting: [[Int]] = [[]]
            var index = 0
            while index < chars.count {
                counter.steps += 1
                let character = chars[index]
                if character == "\\" {
                    if index + 1 < chars.count, chars[index + 1] == open { waiting[openers.count].append(index + 1) }
                    index += 2
                    continue
                }
                if stops(character) {
                    openers.removeAll()
                    waiting = [[]]
                } else if character == open {
                    openers.append(index)
                    waiting.append([])
                } else if character == close {
                    for start in waiting[openers.count] { found[start] = index }
                    if let start = openers.popLast() {
                        found[start] = index
                        waiting.removeLast()
                    } else {
                        waiting[0].removeAll()
                    }
                }
                index += 1
            }
            return found
        }
    }

    /// A `[text](destination)` link at `start`, with the old scan's results; strings are built only once the link is whole.
    static func markdownLink(in chars: [Character], from start: Int, matches: LinkMatches) -> (label: String, url: String, nextIndex: Int)? {
        guard start < chars.count, chars[start] == "[", let textEnd = matches.textClose[start], textEnd > start + 1 else { return nil }
        let openParen = textEnd + 1
        guard openParen < chars.count, chars[openParen] == "(", let destinationEnd = matches.destinationClose[openParen] else {
            return nil
        }
        let rawURL = String(chars[(openParen + 1)..<destinationEnd]).trimmingCharacters(in: .whitespaces)
        guard !rawURL.isEmpty else { return nil }
        return (String(chars[(start + 1)..<textEnd]), rawURL, destinationEnd + 1)
    }

    /// Scans a bare URL in one forward pass tracking bracket balance (`()`, `[]`, `{}`).
    /// Immediately stops at any unmatched closing delimiter, quote, or CJK closing punctuation so
    /// inputs like `(https://example.org/a)입니다.` never eat the trailing closing paren or Korean suffix.
    static func parseBareURL(in chars: [Character], from start: Int) -> (url: String, nextIndex: Int)? {
        let prefixes = ["https://", "http://", "goat-thread://"]
        var matchedPrefixLen: Int?
        for prefix in prefixes {
            let pChars = Array(prefix)
            guard start + pChars.count < chars.count else { continue }
            var ok = true
            for k in 0..<pChars.count {
                if String(chars[start + k]).lowercased() != String(pChars[k]) {
                    ok = false
                    break
                }
            }
            if ok {
                matchedPrefixLen = pChars.count
                break
            }
        }
        guard let prefixLen = matchedPrefixLen else { return nil }

        var end = start + prefixLen
        var openParens = 0
        var openBrackets = 0
        var openBraces = 0

        while end < chars.count {
            let c = chars[end]
            if c.isWhitespace || c == "<" || c == ">" || c == "\"" || c == "'" || c == "`"
                || isHangulOrCJK(c)
                || c == "）" || c == "】" || c == "」" || c == "』" || c == "。" || c == "，" || c == "、"
            {
                break
            }
            if c == "(" {
                openParens += 1
            } else if c == ")" {
                if openParens == 0 { break }
                openParens -= 1
            } else if c == "[" {
                openBrackets += 1
            } else if c == "]" {
                if openBrackets == 0 { break }
                openBrackets -= 1
            } else if c == "{" {
                openBraces += 1
            } else if c == "}" {
                if openBraces == 0 { break }
                openBraces -= 1
            }
            end += 1
        }
        guard end > start + prefixLen else { return nil }

        var trimmedEnd = end
        while trimmedEnd > start + prefixLen {
            let last = chars[trimmedEnd - 1]
            if last == "." || last == "," || last == ";" || last == ":" || last == "!" || last == "?" {
                trimmedEnd -= 1
            } else {
                break
            }
        }

        guard trimmedEnd > start + prefixLen else { return nil }
        let urlString = String(chars[start..<trimmedEnd])
        return (urlString, trimmedEnd)
    }

    static func extractLowercasedScheme(from urlString: String) -> String? {
        guard let colonRange = urlString.range(of: ":") else { return nil }
        let scheme = String(urlString[..<colonRange.lowerBound]).lowercased()
        return scheme.isEmpty ? nil : scheme
    }

    static func bareThreadDisplayLabel(from urlString: String) -> String {
        if let url = URL(string: urlString) {
            let last = url.lastPathComponent
            if !last.isEmpty && last != "/" {
                return last
            }
            if let host = url.host, !host.isEmpty {
                return host
            }
        }
        return urlString.replacingOccurrences(of: "goat-thread://", with: "")
    }
}
