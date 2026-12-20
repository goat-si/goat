import Foundation

/// Bounded thread-safe LRU cache for parsed inline markdown spans with O(1) incremental
/// prefix-extension support so rich streaming paragraphs (e.g. `**start**` + 1,000 word tokens)
/// never reparse from index 0 on every token chunk (C-Gate R3 P1).
private final class InlineMarkdownLRUCache: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var storage: [String: (value: [MarkdownInlineSpan], stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var lastKey: String = ""
    private var lastSpans: [MarkdownInlineSpan] = []
    private var hits: Int = 0
    private var misses: Int = 0

    init(capacity: Int = 256) {
        self.capacity = max(32, capacity)
    }

    /// Byte-identical raw UTF-8 prefix check (C `memcmp`, immune to Unicode NFD/NFC canonical-equivalence
    /// byte-length mismatch so NFD `한` never matches NFC `한` with the wrong UTF-8 offset).
    static func hasByteIdenticalUTF8Prefix(_ string: String, prefix: String) -> Bool {
        var s = string
        var p = prefix
        return s.withUTF8 { sBuf in
            p.withUTF8 { pBuf in
                guard sBuf.count > pBuf.count, let sBase = sBuf.baseAddress, let pBase = pBuf.baseAddress else {
                    return false
                }
                return memcmp(sBase, pBase, pBuf.count) == 0
            }
        }
    }

    func getOrExtend(
        _ key: String,
        suffixHasTrigger: (Substring) -> Bool
    ) -> [MarkdownInlineSpan]? {
        lock.withLock {
            // Fast path 1: exact match on most-recently-parsed string (no Dictionary hash)
            if !lastKey.isEmpty, key == lastKey {
                hits += 1
                return lastSpans
            }
            // Fast path 2: O(1) incremental prefix extension for live streaming paragraphs.
            // Requires byte-identical UTF-8 prefix (prevents NFD/NFC slicing bugs) and guards
            // against ambiguous URL tails (`https://example.` + `org`, `goat-thread://` + `v1/thr`).
            if !lastKey.isEmpty,
               !lastSpans.isEmpty,
               !lastKey.hasSuffix("\\"),
               Self.hasByteIdenticalUTF8Prefix(key, prefix: lastKey)
            {
                let suffixStart = key.utf8.index(key.utf8.startIndex, offsetBy: lastKey.utf8.count)
                let suffix = key[suffixStart...]
                if !suffix.isEmpty, !suffixHasTrigger(suffix) {
                    let suffixStartsWithWhitespace = suffix.first?.isWhitespace == true
                    var canExtend = true
                    if let last = lastSpans.last {
                        switch last {
                        case .link, .boldLink, .threadReference:
                            canExtend = false
                        case .bold, .italic, .boldItalic, .strikethrough, .inlineCode, .inlineMath:
                            if let first = suffix.first, first.isLetter || first.isNumber {
                                canExtend = false
                            }
                        case .text(let prev):
                            if !suffixStartsWithWhitespace {
                                // Guard 1: trailing scheme/URL prefix in plain text (e.g. `goat-thread://` + `v1/thr`)
                                if prev.utf8.contains(0x3A) {
                                    canExtend = false
                                }
                                // Guard 2: punctuation glued directly after a `.link`/`.threadReference`
                                // (e.g. `https://example.` -> `[.link("https://example"), .text(".")]` + `org`)
                                if canExtend,
                                   lastSpans.count >= 2,
                                   !prev.contains(where: \.isWhitespace)
                                {
                                    switch lastSpans[lastSpans.count - 2] {
                                    case .link, .boldLink, .threadReference:
                                        canExtend = false
                                    default:
                                        break
                                    }
                                }
                            }
                        }
                    }
                    if canExtend {
                        var extended = lastSpans
                        let suffixStr = String(suffix)
                        if case .text(let prev) = extended.last {
                            extended[extended.count - 1] = .text(prev + suffixStr)
                        } else {
                            extended.append(.text(suffixStr))
                        }
                        lastKey = key
                        lastSpans = extended
                        hits += 1
                        return extended
                    }
                }
            }
            // Fast path 3: O(1) settled LRU cache hit (for static message blocks on scroll/re-render)
            if let entry = storage[key] {
                hits += 1
                accessClock &+= 1
                storage[key] = (value: entry.value, stamp: accessClock)
                lastKey = key
                lastSpans = entry.value
                return entry.value
            }
            misses += 1
            return nil
        }
    }

    func set(_ key: String, value: [MarkdownInlineSpan]) {
        lock.withLock {
            lastKey = key
            lastSpans = value
            storeLocked(key, value: value)
        }
    }

    private func storeLocked(_ key: String, value: [MarkdownInlineSpan]) {
        accessClock &+= 1
        storage[key] = (value: value, stamp: accessClock)
        if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
            storage.removeValue(forKey: evicted)
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        lock.withLock { (hits, misses, storage.count) }
    }

    func reset() {
        lock.withLock {
            storage.removeAll()
            accessClock = 0
            lastKey = ""
            lastSpans = []
            hits = 0
            misses = 0
        }
    }

    func trimMemory() {
        lock.withLock {
            storage.removeAll()
            lastKey = ""
            lastSpans = []
        }
    }
}

/// Deterministic O(N) inline markdown parser with zero regex backtracking and a UTF-8 plain-text fast path.
/// Supports `**bold**`, `*italic*`, `***bold italic***`, `` `code` ``, `~~strike~~` (`singleTilde: false`),
/// `[label](url)` with balanced URL parens, bare `https?://` links stopping at unmatched closing delimiters
/// (preserving trailing CJK/Korean suffixes such as `(https://example.org/a)입니다.`),
/// `goat-thread://` monochrome thread reference chips (`INLINE-THREAD-REF-01`), and `\n` preservation.
/// Reads made by the feed's markdown scans, so tests can bound their work without a clock.
struct MarkdownScanCounter {
    var steps = 0
}

public enum InlineMarkdownParser {
    static let allowedSchemes: Set<String> = ["http", "https", "mailto", "goat-thread"]
    private static let cache = InlineMarkdownLRUCache(capacity: 256)

    /// Cached entry point used by SwiftUI views to parse each prose block once per unique text,
    /// with O(1) incremental suffix extension during live streaming.
    public static func parseCached(_ source: String) -> [MarkdownInlineSpan] {
        guard !source.isEmpty else { return [] }
        if !containsInlineTriggerByte(source) {
            return [.text(source)]
        }
        if let hit = cache.getOrExtend(source, suffixHasTrigger: containsSuffixBreakByte) {
            return hit
        }
        let parsed = parse(source)
        cache.set(source, value: parsed)
        return parsed
    }

    internal static func cacheStats() -> (hits: Int, misses: Int, count: Int) {
        cache.stats()
    }

    internal static func resetCacheForTesting() {
        cache.reset()
    }

    public static func trimMemory() {
        cache.trimMemory()
    }

    /// Fast O(N) UTF-8 byte scan checking whether `source` contains any inline markdown trigger
    /// (`\`, `` ` ``, `[`, `~`, `*`, `_`, or `:` for URL schemes). Plain prose returns immediately
    /// without allocating `[Character]`.
    static func containsInlineTriggerByte(_ source: String) -> Bool {
        for byte in source.utf8 {
            switch byte {
            case 0x5C, // '\'
                 0x60, // '`'
                 0x5B, // '['
                 0x7E, // '~'
                 0x2A, // '*'
                 0x5F, // '_'
                 0x24, // '$' (currency-safe inline math)
                 0x3A: // ':' (for http://, https://, goat-thread://)
                return true
            default:
                continue
            }
        }
        return false
    }

    /// Conservative check for incremental suffix extension: rejects any byte that could close a prior
    /// link/bracket/paren or open a new inline span (`\`, `` ` ``, `[`, `]`, `(`, `)`, `~`, `*`, `_`, `$`, `:`).
    static func containsSuffixBreakByte(_ suffix: Substring) -> Bool {
        for byte in suffix.utf8 {
            switch byte {
            case 0x5C, // '\'
                 0x60, // '`'
                 0x5B, // '['
                 0x5D, // ']'
                 0x28, // '('
                 0x29, // ')'
                 0x7E, // '~'
                 0x2A, // '*'
                 0x5F, // '_'
                 0x24, // '$'
                 0x3A: // ':'
                return true
            default:
                continue
            }
        }
        return false
    }

    public static func parse(_ source: String) -> [MarkdownInlineSpan] {
        var counter = MarkdownScanCounter()
        return parse(source, counter: &counter)
    }

    struct InlineStyle: OptionSet {
        let rawValue: UInt8
        static let bold = InlineStyle(rawValue: 1 << 0)
        static let italic = InlineStyle(rawValue: 1 << 1)
        static let strikethrough = InlineStyle(rawValue: 1 << 2)
    }

    private static let maxNestingDepth = 4

    /// `parse`, counting the reads of its main loop and of the link match pass, so tests can bound the work without a clock.
    static func parse(_ source: String, counter: inout MarkdownScanCounter) -> [MarkdownInlineSpan] {
        guard !source.isEmpty else { return [] }
        if !containsInlineTriggerByte(source) {
            return [.text(source)]
        }
        return parseChars(Array(source), style: [], depth: 0, counter: &counter)
    }

    static func makeStyledSpan(_ text: String, style: InlineStyle) -> MarkdownInlineSpan {
        if style.contains(.strikethrough) { return .strikethrough(text) }
        if style.contains([.bold, .italic]) { return .boldItalic(text) }
        if style.contains(.bold) { return .bold(text) }
        if style.contains(.italic) { return .italic(text) }
        return .text(text)
    }

    static func appendStyled(_ span: MarkdownInlineSpan, to spans: inout [MarkdownInlineSpan]) {
        switch (spans.last, span) {
        case (.text(let a), .text(let b)):
            spans[spans.count - 1] = .text(a + b)
        case (.bold(let a), .bold(let b)):
            spans[spans.count - 1] = .bold(a + b)
        case (.italic(let a), .italic(let b)):
            spans[spans.count - 1] = .italic(a + b)
        case (.boldItalic(let a), .boldItalic(let b)):
            spans[spans.count - 1] = .boldItalic(a + b)
        case (.strikethrough(let a), .strikethrough(let b)):
            spans[spans.count - 1] = .strikethrough(a + b)
        default:
            spans.append(span)
        }
    }

    static func parseChars(
        _ chars: [Character],
        style: InlineStyle,
        depth: Int,
        counter: inout MarkdownScanCounter
    ) -> [MarkdownInlineSpan] {
        let count = chars.count
        var index = 0
        var spans: [MarkdownInlineSpan] = []
        var plainBuffer = ""
        // Every bracket's and parenthesis' match, found in one pass when the first '[' is reached (iOS parity pass 19
        // P19G-01: scanning forward from each '[' was quadratic on a long line of them).
        var linkMatches: LinkMatches?

        func flushPlain() {
            guard !plainBuffer.isEmpty else { return }
            appendStyled(makeStyledSpan(plainBuffer, style: style), to: &spans)
            plainBuffer.removeAll(keepingCapacity: true)
        }

        func appendSpan(_ span: MarkdownInlineSpan) {
            flushPlain()
            appendStyled(span, to: &spans)
        }

        func appendNested(_ slice: ArraySlice<Character>, adding extra: InlineStyle) {
            let nextStyle = style.union(extra)
            let content = String(slice)
            if depth < maxNestingDepth, containsInlineTriggerByte(content) {
                let nested = parseChars(Array(slice), style: nextStyle, depth: depth + 1, counter: &counter)
                flushPlain()
                for item in nested {
                    appendStyled(item, to: &spans)
                }
            } else {
                appendSpan(makeStyledSpan(content, style: nextStyle))
            }
        }

        while index < count {
            counter.steps += 1
            let ch = chars[index]

            // 0. Inline LaTeX math \(...\) (checked before backslash-punctuation escape)
            if ch == "\\", index + 1 < count, chars[index + 1] == "(" {
                if let (latex, nextIdx) = parseParenInlineMath(in: chars, from: index) {
                    appendSpan(.inlineMath(latex))
                    index = nextIdx
                    continue
                }
            }

            // 1. Backslash escape for markdown punctuation
            if ch == "\\", index + 1 < count, isEscapablePunctuation(chars[index + 1]) {
                plainBuffer.append(chars[index + 1])
                index += 2
                continue
            }

            // 1b. Currency-safe inline LaTeX math $...$ (never hijacks $100-$200, $10/$20, $5 and $10)
            if ch == "$",
               (index == 0 || !isASCIIAlphanumeric(chars[index - 1])),
               let (latex, nextIdx) = parseDollarInlineMath(in: chars, from: index)
            {
                appendSpan(.inlineMath(latex))
                index = nextIdx
                continue
            }

            // 2. Inline code (`...` or ``...``)
            if ch == "`" {
                var tickCount = 0
                while index + tickCount < count, chars[index + tickCount] == "`" {
                    tickCount += 1
                }
                if let closeStart = findMatchingBackticks(in: chars, from: index + tickCount, count: tickCount) {
                    var content = String(chars[(index + tickCount)..<closeStart])
                    if content.count >= 2, content.hasPrefix(" "), content.hasSuffix(" "), content.contains(where: { $0 != " " }) {
                        content = String(content.dropFirst().dropLast())
                    }
                    if !content.isEmpty {
                        appendSpan(.inlineCode(content))
                        index = closeStart + tickCount
                        continue
                    }
                }
                plainBuffer.append(contentsOf: chars[index..<(index + tickCount)])
                index += tickCount
                continue
            }

            // 3. Markdown link [label](url)
            if ch == "[" {
                if linkMatches == nil { linkMatches = LinkMatches(chars, counter: &counter) }
                if let matches = linkMatches, let (rawLabel, urlStr, nextIdx) = markdownLink(in: chars, from: index, matches: matches) {
                    let (label, labelWasBold) = Self.stripOuterEmphasisDelimiters(from: rawLabel)
                    let isBoldLink = style.contains(.bold) || labelWasBold
                    if let scheme = extractLowercasedScheme(from: urlStr), allowedSchemes.contains(scheme) {
                        if scheme == "goat-thread" {
                            appendSpan(.threadReference(label: label, urlString: urlStr))
                        } else {
                            appendSpan(isBoldLink ? .boldLink(label: label, urlString: urlStr) : .link(label: label, urlString: urlStr))
                        }
                    } else if case .file = ThreadFeedLink.classify(urlStr) {
                        // A workspace path or file: URL stays a link; the renderer decides whether it can open it
                        // (RN resolveMarkdownLinkPresentation, lib/markdownLinks.ts).
                        appendSpan(isBoldLink ? .boldLink(label: label, urlString: urlStr) : .link(label: label, urlString: urlStr))
                    } else {
                        // Reject unsafe schemes (e.g. javascript:) as plain non-clickable text
                        plainBuffer.append(label)
                    }
                    index = nextIdx
                    continue
                }
            }

            // 4. Bare URL (https://, http://, goat-thread://)
            if (ch == "h" || ch == "H" || ch == "g" || ch == "G"),
               (index == 0 || !isAlphanumeric(chars[index - 1])),
               let (cleanURL, trailingIdx) = parseBareURL(in: chars, from: index)
            {
                let lower = cleanURL.lowercased()
                if lower.hasPrefix("goat-thread://") {
                    appendSpan(.threadReference(label: bareThreadDisplayLabel(from: cleanURL), urlString: cleanURL))
                } else {
                    appendSpan(.link(label: cleanURL, urlString: cleanURL))
                }
                index = trailingIdx
                continue
            }

            // 5. Double-tilde strikethrough ~~...~~ (strictly singleTilde: false per DESIGN.md §9)
            if !style.contains(.strikethrough), ch == "~", index + 1 < count, chars[index + 1] == "~" {
                if let closeIdx = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["~", "~"], linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 2
                {
                    appendNested(chars[(index + 2)..<closeIdx], adding: .strikethrough)
                    index = closeIdx + 2
                    continue
                }
            }

            // 6. Bold + Italic ***...***
            if !style.contains([.bold, .italic]), ch == "*", index + 2 < count, chars[index + 1] == "*", chars[index + 2] == "*" {
                if let closeIdx = findClosingDelimiter(in: chars, from: index + 3, delimiter: ["*", "*", "*"], linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 3
                {
                    let slice = chars[(index + 3)..<closeIdx]
                    if slice.first != " " && slice.last != " " {
                        appendNested(slice, adding: [.bold, .italic])
                        index = closeIdx + 3
                        continue
                    }
                }
            }

            // 7. Bold **...**
            if !style.contains(.bold), ch == "*", index + 1 < count, chars[index + 1] == "*" {
                if let closeIdx = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["*", "*"], linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 2
                {
                    let slice = chars[(index + 2)..<closeIdx]
                    if slice.first != " " && slice.last != " " {
                        appendNested(slice, adding: .bold)
                        index = closeIdx + 2
                        continue
                    }
                }
            }

            // 8. Underscore bold __...__ (ASCII-only intraword guard so snake_case stays intact while Korean __결론__은 works)
            if !style.contains(.bold), ch == "_", index + 1 < count, chars[index + 1] == "_",
               (index == 0 || !isASCIIAlphanumeric(chars[index - 1]))
            {
                if let closeIdx = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["_", "_"], linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 2,
                   (closeIdx + 2 >= count || !isASCIIAlphanumeric(chars[closeIdx + 2]))
                {
                    let slice = chars[(index + 2)..<closeIdx]
                    if slice.first != " " && slice.last != " " {
                        appendNested(slice, adding: .bold)
                        index = closeIdx + 2
                        continue
                    }
                }
            }

            // 9. Italic *...*
            if !style.contains(.italic), ch == "*", (index + 1 >= count || chars[index + 1] != "*") {
                if let closeIdx = findSingleItalicClose(in: chars, from: index + 1, marker: "*", linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 1
                {
                    let slice = chars[(index + 1)..<closeIdx]
                    if slice.first != " " && slice.last != " " && !slice.contains("\n") {
                        appendNested(slice, adding: .italic)
                        index = closeIdx + 1
                        continue
                    }
                }
            }

            // 10. Underscore italic _..._ (ASCII-only intraword guard so foo_bar_baz stays intact while Korean _강조_가 works)
            if !style.contains(.italic), ch == "_",
               (index + 1 >= count || chars[index + 1] != "_"),
               (index == 0 || !isASCIIAlphanumeric(chars[index - 1]))
            {
                if let closeIdx = findSingleItalicClose(in: chars, from: index + 1, marker: "_", linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 1,
                   (closeIdx + 1 >= count || !isASCIIAlphanumeric(chars[closeIdx + 1]))
                {
                    let slice = chars[(index + 1)..<closeIdx]
                    if slice.first != " " && slice.last != " " && !slice.contains("\n") {
                        appendNested(slice, adding: .italic)
                        index = closeIdx + 1
                        continue
                    }
                }
            }

            plainBuffer.append(ch)
            index += 1
        }

        flushPlain()
        return spans
    }
}
