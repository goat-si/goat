import Foundation

/// Bounded thread-safe LRU cache for parsed inline markdown spans with O(1) incremental
/// prefix-extension support so rich streaming paragraphs never reparse from index 0 on every chunk.
private final class InlineMarkdownLRUCache: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var storage: [String: (value: [MarkdownInlineSpan], stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var lastKey: String = ""
    private var lastSpans: [MarkdownInlineSpan] = []
    private var hits: Int = 0
    private var misses: Int = 0

    init(capacity: Int = 256) { self.capacity = max(32, capacity) }

    static func hasByteIdenticalUTF8Prefix(_ string: String, prefix: String) -> Bool {
        var s = string, p = prefix
        return s.withUTF8 { sBuf in
            p.withUTF8 { pBuf in
                guard sBuf.count > pBuf.count, let sBase = sBuf.baseAddress, let pBase = pBuf.baseAddress else { return false }
                return memcmp(sBase, pBase, pBuf.count) == 0
            }
        }
    }

    func getOrExtend(_ key: String, suffixHasTrigger: (Substring) -> Bool) -> [MarkdownInlineSpan]? {
        lock.withLock {
            if !lastKey.isEmpty, key == lastKey { hits += 1; return lastSpans }
            if !lastKey.isEmpty, !lastSpans.isEmpty, !lastKey.hasSuffix("\\"),
               Self.hasByteIdenticalUTF8Prefix(key, prefix: lastKey)
            {
                let suffix = key[key.utf8.index(key.utf8.startIndex, offsetBy: lastKey.utf8.count)...]
                if !suffix.isEmpty, !suffixHasTrigger(suffix) {
                    let startsWithWS = suffix.first?.isWhitespace == true
                    // The next piece can be the rest of a mark's attributes, which must not become text.
                    var canExtend = !InlineMarkScanner.mayContain(lastKey)
                    if let last = lastSpans.last {
                        switch last {
                        case .link, .boldLink, .threadReference: canExtend = false
                        case .bold, .italic, .boldItalic, .strikethrough, .inlineCode, .inlineMath:
                            if let first = suffix.first, first.isLetter || first.isNumber { canExtend = false }
                        case .text(let prev):
                            if !startsWithWS {
                                if prev.utf8.contains(0x3A) { canExtend = false }
                                if canExtend, lastSpans.count >= 2, !prev.contains(where: \.isWhitespace) {
                                    switch lastSpans[lastSpans.count - 2] {
                                    case .link, .boldLink, .threadReference: canExtend = false
                                    default: break
                                    }
                                }
                            }
                        }
                    }
                    if canExtend {
                        var extended = lastSpans
                        let suffixStr = String(suffix)
                        if case .text(let prev) = extended.last { extended[extended.count - 1] = .text(prev + suffixStr) }
                        else { extended.append(.text(suffixStr)) }
                        lastKey = key; lastSpans = extended; hits += 1
                        return extended
                    }
                }
            }
            if let entry = storage[key] {
                hits += 1; accessClock &+= 1
                storage[key] = (value: entry.value, stamp: accessClock)
                lastKey = key; lastSpans = entry.value
                return entry.value
            }
            misses += 1
            return nil
        }
    }

    func set(_ key: String, value: [MarkdownInlineSpan]) {
        lock.withLock {
            lastKey = key; lastSpans = value; accessClock &+= 1
            storage[key] = (value: value, stamp: accessClock)
            if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: evicted)
            }
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) { lock.withLock { (hits, misses, storage.count) } }

    func reset() {
        lock.withLock { storage.removeAll(); accessClock = 0; lastKey = ""; lastSpans = []; hits = 0; misses = 0 }
    }

    func trimMemory() {
        lock.withLock { storage.removeAll(); lastKey = ""; lastSpans = [] }
    }
}

/// Reads made by the feed's markdown scans, so tests can bound their work without a clock.
struct MarkdownScanCounter {
    var steps = 0
}

/// Deterministic O(N) inline markdown parser facade.
/// Routes production parsing directly to Rust `markdown_ffi` (`RustRichMarkdownBridge`) under
/// `#if canImport(GoatClientCore)`, keeping a compact headless SwiftPM fallback ONLY when `GoatClientCore` is absent.
public enum InlineMarkdownParser {
    private static let cache = InlineMarkdownLRUCache(capacity: 256)

    public static func parseCached(_ source: String) -> [MarkdownInlineSpan] {
        guard !source.isEmpty else { return [] }
        if !containsInlineTriggerByte(source) { return [.text(source)] }
        if let hit = cache.getOrExtend(source, suffixHasTrigger: containsSuffixBreakByte) { return hit }
        let parsed = parse(source)
        cache.set(source, value: parsed)
        return parsed
    }

    internal static func cacheStats() -> (hits: Int, misses: Int, count: Int) { cache.stats() }
    internal static func resetCacheForTesting() { cache.reset() }
    public static func trimMemory() { cache.trimMemory() }

    static func containsInlineTriggerByte(_ source: String) -> Bool {
        source.utf8.contains { byte in
            byte == 0x5C || byte == 0x60 || byte == 0x5B || byte == 0x7E
                || byte == 0x2A || byte == 0x5F || byte == 0x24 || byte == 0x3A
        }
    }

    static func containsSuffixBreakByte(_ suffix: Substring) -> Bool {
        suffix.utf8.contains { byte in
            byte == 0x5C || byte == 0x60 || byte == 0x5B || byte == 0x5D
                || byte == 0x28 || byte == 0x29 || byte == 0x7E || byte == 0x2A
                || byte == 0x5F || byte == 0x24 || byte == 0x3A
        }
    }

    public static func parse(_ source: String) -> [MarkdownInlineSpan] {
        var counter = MarkdownScanCounter()
        return parse(source, counter: &counter)
    }

    static func parse(_ source: String, counter: inout MarkdownScanCounter) -> [MarkdownInlineSpan] {
        guard !source.isEmpty else { return [] }
        if !containsInlineTriggerByte(source) { return [.text(source)] }
        #if canImport(GoatClientCore)
        counter.steps += source.count
        return RustRichMarkdownBridge.parseInlineSpansViaRustFFI(source, preserveSoftBreaks: true)
        #else
        return parseChars(Array(source), style: [], depth: 0, counter: &counter)
        #endif
    }

    /// Single-pass O(N) bracket/paren match table (retained for `ThreadFeedMarkdownScanTests` parity on all platforms).
    struct LinkMatches {
        let textClose: [Int: Int]
        let destinationClose: [Int: Int]

        init(_ chars: [Character], counter: inout MarkdownScanCounter) {
            textClose = Self.closes(chars, open: "[", close: "]", stops: { $0 == "\n" }, counter: &counter)
            destinationClose = Self.closes(chars, open: "(", close: ")", stops: { $0.isWhitespace || $0 == "\n" }, counter: &counter)
        }

        static func closes(
            _ chars: [Character], open: Character, close: Character, stops: (Character) -> Bool, counter: inout MarkdownScanCounter
        ) -> [Int: Int] {
            var found: [Int: Int] = [:], openers: [Int] = [], waiting: [[Int]] = [[]], index = 0
            while index < chars.count {
                counter.steps += 1
                let ch = chars[index]
                if ch == "\\" {
                    if index + 1 < chars.count, chars[index + 1] == open { waiting[openers.count].append(index + 1) }
                    index += 2; continue
                }
                if stops(ch) { openers.removeAll(); waiting = [[]] }
                else if ch == open { openers.append(index); waiting.append([]) }
                else if ch == close {
                    for start in waiting[openers.count] { found[start] = index }
                    if let start = openers.popLast() { found[start] = index; waiting.removeLast() } else { waiting[0].removeAll() }
                }
                index += 1
            }
            return found
        }
    }

    static func markdownLink(in chars: [Character], from start: Int, matches: LinkMatches) -> (label: String, url: String, nextIndex: Int)? {
        guard start < chars.count, chars[start] == "[", let textEnd = matches.textClose[start], textEnd > start + 1 else { return nil }
        let openParen = textEnd + 1
        guard openParen < chars.count, chars[openParen] == "(", let destEnd = matches.destinationClose[openParen] else { return nil }
        let rawURL = String(chars[(openParen + 1)..<destEnd]).trimmingCharacters(in: .whitespaces)
        return rawURL.isEmpty ? nil : (String(chars[(start + 1)..<textEnd]), rawURL, destEnd + 1)
    }

    // MARK: - Headless SwiftPM Fallback (Compiled ONLY when `GoatClientCore` is absent)

    #if !canImport(GoatClientCore)
    private static let allowedSchemes: Set<String> = ["http", "https", "mailto", "goat-thread"]
    private static let escapablePunctuation: Set<Character> = [
        "\\", "`", "*", "_", "{", "}", "[", "]", "(", ")", "#", "+", "-", ".", "!", "~", "|", "$",
    ]
    private static let maxNestingDepth = 4

    private struct InlineStyle: OptionSet {
        let rawValue: UInt8
        static let bold = InlineStyle(rawValue: 1 << 0)
        static let italic = InlineStyle(rawValue: 1 << 1)
        static let strikethrough = InlineStyle(rawValue: 1 << 2)
    }

    private static func makeStyledSpan(_ text: String, style: InlineStyle) -> MarkdownInlineSpan {
        if style.contains(.strikethrough) { return .strikethrough(text) }
        if style.contains([.bold, .italic]) { return .boldItalic(text) }
        if style.contains(.bold) { return .bold(text) }
        if style.contains(.italic) { return .italic(text) }
        return .text(text)
    }

    private static func appendStyled(_ span: MarkdownInlineSpan, to spans: inout [MarkdownInlineSpan]) {
        switch (spans.last, span) {
        case (.text(let a), .text(let b)): spans[spans.count - 1] = .text(a + b)
        case (.bold(let a), .bold(let b)): spans[spans.count - 1] = .bold(a + b)
        case (.italic(let a), .italic(let b)): spans[spans.count - 1] = .italic(a + b)
        case (.boldItalic(let a), .boldItalic(let b)): spans[spans.count - 1] = .boldItalic(a + b)
        case (.strikethrough(let a), .strikethrough(let b)): spans[spans.count - 1] = .strikethrough(a + b)
        default: spans.append(span)
        }
    }

    private static func parseChars(
        _ chars: [Character], style: InlineStyle, depth: Int, counter: inout MarkdownScanCounter
    ) -> [MarkdownInlineSpan] {
        let count = chars.count
        var index = 0, spans: [MarkdownInlineSpan] = [], plain = "", linkMatches: LinkMatches?
        func flush() {
            guard !plain.isEmpty else { return }
            appendStyled(makeStyledSpan(plain, style: style), to: &spans)
            plain.removeAll(keepingCapacity: true)
        }
        func emit(_ span: MarkdownInlineSpan) { flush(); appendStyled(span, to: &spans) }
        func emitNested(_ slice: ArraySlice<Character>, adding extra: InlineStyle) {
            let nextStyle = style.union(extra), content = String(slice)
            if depth < maxNestingDepth, containsInlineTriggerByte(content) {
                flush()
                for item in parseChars(Array(slice), style: nextStyle, depth: depth + 1, counter: &counter) {
                    appendStyled(item, to: &spans)
                }
            } else { emit(makeStyledSpan(content, style: nextStyle)) }
        }

        while index < count {
            counter.steps += 1
            let ch = chars[index]
            if ch == "\\", index + 1 < count, chars[index + 1] == "(", let m = parseParenInlineMath(in: chars, from: index) {
                emit(.inlineMath(m.latex)); index = m.nextIndex; continue
            }
            if ch == "\\", index + 1 < count, escapablePunctuation.contains(chars[index + 1]) {
                plain.append(chars[index + 1]); index += 2; continue
            }
            if ch == "$", (index == 0 || !isASCIIAlnum(chars[index - 1])), let m = parseDollarInlineMath(in: chars, from: index) {
                emit(.inlineMath(m.latex)); index = m.nextIndex; continue
            }
            if ch == "`" {
                var ticks = 0; while index + ticks < count, chars[index + ticks] == "`" { ticks += 1 }
                if let close = findMatchingBackticks(in: chars, from: index + ticks, count: ticks) {
                    var content = String(chars[(index + ticks)..<close])
                    if content.count >= 2, content.hasPrefix(" "), content.hasSuffix(" "), content.contains(where: { $0 != " " }) {
                        content = String(content.dropFirst().dropLast())
                    }
                    if !content.isEmpty { emit(.inlineCode(content)); index = close + ticks; continue }
                }
                plain.append(contentsOf: chars[index..<(index + ticks)]); index += ticks; continue
            }
            // The brackets of `:mark[...]` belong to the mark.
            if ch == "[", !String(chars[max(0, index - 5)..<index]).elementsEqual(":mark") {
                if linkMatches == nil { linkMatches = LinkMatches(chars, counter: &counter) }
                if let matches = linkMatches, let (rawLabel, urlStr, nextIdx) = markdownLink(in: chars, from: index, matches: matches) {
                    let (label, labelBold) = stripOuterEmphasisDelimiters(from: rawLabel)
                    let isBold = style.contains(.bold) || labelBold
                    if let scheme = urlStr.firstIndex(of: ":").map({ String(urlStr[..<$0]).lowercased() }),
                       !scheme.isEmpty, allowedSchemes.contains(scheme)
                    {
                        emit(scheme == "goat-thread" ? .threadReference(label: label, urlString: urlStr)
                            : (isBold ? .boldLink(label: label, urlString: urlStr) : .link(label: label, urlString: urlStr)))
                    } else if case .thread(let threadID) = RustRichMarkdownBridge.classifyMarkdownLink(urlStr) {
                        emit(.threadReference(label: label, urlString: RustRichMarkdownBridge.threadReferenceURL(threadID)))
                    } else if GoatArtifactLink(urlStr) != nil {
                        emit(.threadReference(label: GoatArtifactLink.chipLabel(label, href: urlStr), urlString: urlStr))
                    } else if let url = URL(string: urlStr), GoatAppLink.destination(of: url) != nil {
                        emit(isBold ? .boldLink(label: label, urlString: urlStr) : .link(label: label, urlString: urlStr))
                    } else if case .file = ThreadFeedLink.classify(urlStr) {
                        emit(isBold ? .boldLink(label: label, urlString: urlStr) : .link(label: label, urlString: urlStr))
                    } else { plain.append(label) }
                    index = nextIdx; continue
                }
            }
            if ch == "c" || ch == "C", index == 0 || !(chars[index - 1].isLetter || chars[index - 1].isNumber),
               let (link, threadID, end) = bareCodexLink(in: chars, from: index)
            {
                emit(.threadReference(label: link, urlString: RustRichMarkdownBridge.threadReferenceURL(threadID)))
                index = end; continue
            }
            if (ch == "h" || ch == "H" || ch == "g" || ch == "G"),
               (index == 0 || !(chars[index - 1].isLetter || chars[index - 1].isNumber)),
               let (cleanURL, trailingIdx) = parseBareURL(in: chars, from: index)
            {
                emit(cleanURL.lowercased().hasPrefix("goat-thread://")
                    ? .threadReference(label: bareThreadDisplayLabel(from: cleanURL), urlString: cleanURL)
                    : .link(label: cleanURL, urlString: cleanURL))
                index = trailingIdx; continue
            }
            if !style.contains(.strikethrough), ch == "~", index + 1 < count, chars[index + 1] == "~",
               let close = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["~", "~"], linkMatches: &linkMatches, counter: &counter),
               close > index + 2
            {
                emitNested(chars[(index + 2)..<close], adding: .strikethrough); index = close + 2; continue
            }
            if !style.contains([.bold, .italic]), ch == "*", index + 2 < count, chars[index + 1] == "*", chars[index + 2] == "*",
               let close = findClosingDelimiter(in: chars, from: index + 3, delimiter: ["*", "*", "*"], linkMatches: &linkMatches, counter: &counter),
               close > index + 3, chars[index + 3] != " ", chars[close - 1] != " "
            {
                emitNested(chars[(index + 3)..<close], adding: [.bold, .italic]); index = close + 3; continue
            }
            if !style.contains(.bold), ch == "*", index + 1 < count, chars[index + 1] == "*",
               let close = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["*", "*"], linkMatches: &linkMatches, counter: &counter),
               close > index + 2, chars[index + 2] != " ", chars[close - 1] != " "
            {
                emitNested(chars[(index + 2)..<close], adding: .bold); index = close + 2; continue
            }
            if !style.contains(.bold), ch == "_", index + 1 < count, chars[index + 1] == "_",
               (index == 0 || !isASCIIAlnum(chars[index - 1])),
               let close = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["_", "_"], linkMatches: &linkMatches, counter: &counter),
               close > index + 2, (close + 2 >= count || !isASCIIAlnum(chars[close + 2])),
               chars[index + 2] != " ", chars[close - 1] != " "
            {
                emitNested(chars[(index + 2)..<close], adding: .bold); index = close + 2; continue
            }
            if !style.contains(.italic), ch == "*", (index + 1 >= count || chars[index + 1] != "*"),
               let close = findSingleItalicClose(in: chars, from: index + 1, marker: "*", linkMatches: &linkMatches, counter: &counter),
               close > index + 1, chars[index + 1] != " ", chars[close - 1] != " ", !chars[(index + 1)..<close].contains("\n")
            {
                emitNested(chars[(index + 1)..<close], adding: .italic); index = close + 1; continue
            }
            if !style.contains(.italic), ch == "_", (index + 1 >= count || chars[index + 1] != "_"),
               (index == 0 || !isASCIIAlnum(chars[index - 1])),
               let close = findSingleItalicClose(in: chars, from: index + 1, marker: "_", linkMatches: &linkMatches, counter: &counter),
               close > index + 1, (close + 1 >= count || !isASCIIAlnum(chars[close + 1])),
               chars[index + 1] != " ", chars[close - 1] != " ", !chars[(index + 1)..<close].contains("\n")
            {
                emitNested(chars[(index + 1)..<close], adding: .italic); index = close + 1; continue
            }
            plain.append(ch); index += 1
        }
        flush()
        return spans
    }

    private static func isASCIIAlnum(_ ch: Character) -> Bool { ch.isASCII && (ch.isLetter || ch.isNumber) }
    private static func isASCIIDigit(_ ch: Character) -> Bool { ch.isASCII && ch.isNumber }

    private static func isHangulOrCJK(_ ch: Character) -> Bool {
        guard let v = ch.unicodeScalars.first?.value else { return false }
        return (0x1100...0x11FF).contains(v) || (0x3000...0x30FF).contains(v) || (0x3130...0x318F).contains(v)
            || (0x4E00...0x9FFF).contains(v) || (0xAC00...0xD7AF).contains(v) || (0xFF00...0xFFEF).contains(v)
    }

    private static func stripOuterEmphasisDelimiters(from raw: String) -> (label: String, isBold: Bool) {
        var current = raw, isBold = false
        for marker in ["***", "**", "__", "~~"] {
            while current.count > marker.count * 2, current.hasPrefix(marker), current.hasSuffix(marker) {
                let inner = String(current.dropFirst(marker.count).dropLast(marker.count))
                guard inner.first != " ", inner.last != " ", !inner.isEmpty else { break }
                if marker != "~~" { isBold = true }
                current = inner
            }
        }
        return (current, isBold)
    }

    private static func parseParenInlineMath(in chars: [Character], from start: Int) -> (latex: String, nextIndex: Int)? {
        guard start + 2 < chars.count, chars[start] == "\\", chars[start + 1] == "(" else { return nil }
        var i = start + 2
        while i + 1 < chars.count {
            if chars[i] == "\n", chars[i + 1] == "\n" { return nil }
            if chars[i] == "\\", chars[i + 1] == ")" {
                let content = String(chars[(start + 2)..<i]).trimmingCharacters(in: .whitespacesAndNewlines)
                return content.isEmpty ? nil : (content, i + 2)
            }
            i += 1
        }
        return nil
    }

    private static func parseDollarInlineMath(in chars: [Character], from start: Int) -> (latex: String, nextIndex: Int)? {
        guard start + 2 < chars.count, chars[start] == "$", chars[start + 1] != "$", !chars[start + 1].isWhitespace else { return nil }
        var i = start + 1
        while i < chars.count {
            let c = chars[i]
            if c == "\\" { i += 2; continue }
            if c == "\n" { return nil }
            if c == "`" {
                var t = 0; while i + t < chars.count, chars[i + t] == "`" { t += 1 }
                i = (findMatchingBackticks(in: chars, from: i + t, count: t) ?? i) + t; continue
            }
            if c == "$" {
                guard i > start + 1, !chars[i - 1].isWhitespace else { return nil }
                if i + 1 < chars.count, (isASCIIDigit(chars[i + 1]) || chars[i + 1] == "$") { return nil }
                let content = String(chars[(start + 1)..<i]), trimmed = content.trimmingCharacters(in: .whitespaces)
                if let first = trimmed.first, isASCIIDigit(first),
                   !trimmed.contains(where: { "\\^_=<> {}+*".contains($0) && $0 != " " }) { return nil }
                return trimmed.isEmpty ? nil : (content, i + 1)
            }
            i += 1
        }
        return nil
    }

    private static func findMatchingBackticks(in chars: [Character], from start: Int, count target: Int) -> Int? {
        var i = start
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0; while i + run < chars.count, chars[i + run] == "`" { run += 1 }
                if run == target { return i }
                i += run
            } else { i += 1 }
        }
        return nil
    }

    private static func linkEndIndex(
        in chars: [Character], from open: Int, linkMatches: inout LinkMatches?, counter: inout MarkdownScanCounter
    ) -> Int? {
        guard open < chars.count, chars[open] == "[" else { return nil }
        if linkMatches == nil { linkMatches = LinkMatches(chars, counter: &counter) }
        guard let m = linkMatches, let textEnd = m.textClose[open], textEnd > open + 1,
              textEnd + 1 < chars.count, chars[textEnd + 1] == "(",
              let destEnd = m.destinationClose[textEnd + 1], destEnd > textEnd + 2 else { return nil }
        return destEnd + 1
    }

    private static func findClosingDelimiter(
        in chars: [Character], from start: Int, delimiter: [Character], linkMatches: inout LinkMatches?, counter: inout MarkdownScanCounter
    ) -> Int? {
        let dCount = delimiter.count
        var i = start
        while i + dCount <= chars.count {
            if chars[i] == "\\" { i += 2; continue }
            if chars[i] == "`" {
                var t = 0; while i + t < chars.count, chars[i + t] == "`" { t += 1 }
                i = (findMatchingBackticks(in: chars, from: i + t, count: t) ?? i) + t; continue
            }
            if chars[i] == "[", let after = linkEndIndex(in: chars, from: i, linkMatches: &linkMatches, counter: &counter) { i = after; continue }
            if (0..<dCount).allSatisfy({ chars[i + $0] == delimiter[$0] }) {
                if dCount == 2, delimiter[0] == "*", i + 2 < chars.count, chars[i + 2] == "*" {
                    var singles = 0, s = start
                    while s < i {
                        if chars[s] == "\\" { s += 2; continue }
                        if chars[s] == "*" {
                            var r = 0; while s + r < i, chars[s + r] == "*" { r += 1 }
                            if r == 1 { singles += 1 }; s += r; continue
                        }
                        s += 1
                    }
                    if singles % 2 == 1 {
                        var end = i + 2; while end < chars.count, chars[end] == "*" { end += 1 }
                        return end - 2
                    }
                }
                return i
            }
            i += 1
        }
        return nil
    }

    private static func findSingleItalicClose(
        in chars: [Character], from start: Int, marker: Character, linkMatches: inout LinkMatches?, counter: inout MarkdownScanCounter
    ) -> Int? {
        var i = start
        while i < chars.count {
            if chars[i] == "\\" { i += 2; continue }
            if chars[i] == "\n" { return nil }
            if chars[i] == "`" {
                var t = 0; while i + t < chars.count, chars[i + t] == "`" { t += 1 }
                i = (findMatchingBackticks(in: chars, from: i + t, count: t) ?? i) + t; continue
            }
            if chars[i] == "[", let after = linkEndIndex(in: chars, from: i, linkMatches: &linkMatches, counter: &counter) { i = after; continue }
            if chars[i] == marker {
                if i + 1 < chars.count, chars[i + 1] == marker { i += 2; continue }
                return i
            }
            i += 1
        }
        return nil
    }

    private static func parseBareURL(in chars: [Character], from start: Int) -> (url: String, nextIndex: Int)? {
        var prefixLen: Int?
        for prefix in ["https://", "http://", "goat-thread://"] {
            let p = Array(prefix)
            guard start + p.count < chars.count else { continue }
            if (0..<p.count).allSatisfy({ String(chars[start + $0]).lowercased() == String(p[$0]) }) {
                prefixLen = p.count; break
            }
        }
        guard let pLen = prefixLen else { return nil }
        var end = start + pLen, parens = 0, brackets = 0, braces = 0
        while end < chars.count {
            let c = chars[end]
            if c.isWhitespace || "<>\"'`）】」』。，、".contains(c) || isHangulOrCJK(c) { break }
            if c == "(" { parens += 1 } else if c == ")" { if parens == 0 { break }; parens -= 1 }
            else if c == "[" { brackets += 1 } else if c == "]" { if brackets == 0 { break }; brackets -= 1 }
            else if c == "{" { braces += 1 } else if c == "}" { if braces == 0 { break }; braces -= 1 }
            end += 1
        }
        var trimmedEnd = end
        while trimmedEnd > start + pLen, ".,;:!?".contains(chars[trimmedEnd - 1]) { trimmedEnd -= 1 }
        return trimmedEnd > start + pLen ? (String(chars[start..<trimmedEnd]), trimmedEnd) : nil
    }

    /// Only a whole session id is a link, so `codex://threads/new` stays text.
    private static func bareCodexLink(in chars: [Character], from start: Int) -> (link: String, threadID: String, nextIndex: Int)? {
        let end = start + CodexThreadLink.prefix.count + 36
        guard end <= chars.count, let threadID = CodexThreadLink.threadID(ofLink: String(chars[start..<end])),
              end == chars.count || !((chars[end].isASCII && (chars[end].isLetter || chars[end].isNumber)) || "-_/?#".contains(chars[end])) else { return nil }
        return (String(chars[start..<end]), threadID, end)
    }

    private static func bareThreadDisplayLabel(from urlString: String) -> String {
        if let url = URL(string: urlString) {
            let last = url.lastPathComponent
            if !last.isEmpty && last != "/" { return last }
            if let host = url.host, !host.isEmpty { return host }
        }
        return urlString.replacingOccurrences(of: "goat-thread://", with: "")
    }
    #endif
}
