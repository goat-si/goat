import Foundation

public enum ThreadDetailLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(ThreadDetailSnapshot)
    case failed(String)
}

public struct ThreadScrollAnchorState: Sendable, Equatable {
    public var isPinnedToBottom: Bool
    public var unreadWhileDetachedCount: Int
    public var isUserDragging: Bool
    /// Counts the screen's jumps to the newest row (Latest, a send, the load), so the feed tells them from a find reveal.
    public var latestJumps: Int = 0
    /// Counts find-in-thread reveals, so the feed stops following the end even for a match among its last rows.
    public var findReveals: Int = 0

    public init(
        isPinnedToBottom: Bool = true,
        unreadWhileDetachedCount: Int = 0,
        isUserDragging: Bool = false
    ) {
        self.isPinnedToBottom = isPinnedToBottom
        self.unreadWhileDetachedCount = unreadWhileDetachedCount
        self.isUserDragging = isUserDragging
    }
}

/// Surface hierarchy tier per `DESIGN.md §2` & `PHIL-01`:
/// - `.l2UserBubble`: Trailing-aligned matte bubble (`14pt` radius, `1pt` hairline rim) for `.user`.
/// - `.l1FlatCanvas`: Open transparent canvas (zero outer card/border) for `.assistant`, `.system`, `.tool`.
public enum ThreadMessageSurfaceTier: Sendable, Equatable {
    case l1FlatCanvas
    case l2UserBubble

    public static func tier(for role: ThreadMessageRole) -> ThreadMessageSurfaceTier {
        switch role {
        case .user:
            return .l2UserBubble
        case .assistant, .system, .tool:
            return .l1FlatCanvas
        }
    }
}

/// Semantic line classification for unified diffs (`DESIGN.md §9`, Audit-N2 P0-6).
/// Distinguishes file headers (`+++ b/...`, `--- a/...`, `diff --git ...`) — including non-git
/// multi-file unified diffs — from content edits like `+++counter` or `---counter` inside diff hunks.
public enum ThreadDiffLineKind: Sendable, Equatable {
    case fileHeader
    case hunkHeader
    case addition
    case deletion
    case context

    public static func classify(_ line: String) -> ThreadDiffLineKind {
        classify(line, insideHunk: false)
    }

    public static func classify(_ line: String, insideHunk: Bool) -> ThreadDiffLineKind {
        if line.hasPrefix("@@") {
            return .hunkHeader
        }
        if !insideHunk {
            if isFileHeaderPlus(line)
                || isFileHeaderMinus(line)
                || line.hasPrefix("diff --git ")
                || line.hasPrefix("index ")
            {
                return .fileHeader
            }
        }
        if line.hasPrefix("+") {
            return .addition
        }
        if line.hasPrefix("-") {
            return .deletion
        }
        return .context
    }

    /// Context-aware unified diff line classification accepting a raw unified diff string,
    /// normalizing CRLF (`\r\n`) and CR (`\r`) line endings so blank lines are never injected
    /// between lines to corrupt hunk counts (C-Gate R4 P2).
    public static func classifyUnifiedDiff(_ unifiedDiff: String) -> [(line: String, kind: ThreadDiffLineKind)] {
        let normalized = unifiedDiff
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        return classifyLines(normalized.components(separatedBy: "\n"))
    }

    /// Context-aware unified diff line classification tracking hunk line counts (`@@ -a,b +c,d @@`)
    /// and git/non-git multi-file boundaries so in-hunk `--- before` / `+++ after` / `---counter` /
    /// `+++counter` stay deletions/additions while subsequent file headers classify as `.fileHeader`.
    public static func classifyLines(_ lines: [String]) -> [(line: String, kind: ThreadDiffLineKind)] {
        var insideHunk = false
        var remainingOldLines = 0
        var remainingNewLines = 0
        var hasTrackedHunkCounts = false

        var results: [(line: String, kind: ThreadDiffLineKind)] = []
        results.reserveCapacity(lines.count)
        for index in lines.indices {
            let line = lines[index]
            if line.hasPrefix("diff --git ") {
                insideHunk = false
                remainingOldLines = 0
                remainingNewLines = 0
                hasTrackedHunkCounts = false
            } else if insideHunk,
                      !hasTrackedHunkCounts,
                      isFileHeaderMinus(line),
                      index + 1 < lines.count,
                      isFileHeaderPlus(lines[index + 1])
            {
                // Fallback for malformed hunk headers lacking valid counts
                insideHunk = false
            }

            let kind = classify(line, insideHunk: insideHunk)
            results.append((line, kind))

            if kind == .hunkHeader {
                insideHunk = true
                if let counts = parseHunkLineCounts(line) {
                    remainingOldLines = counts.oldCount
                    remainingNewLines = counts.newCount
                    hasTrackedHunkCounts = true
                    if remainingOldLines == 0 && remainingNewLines == 0 {
                        insideHunk = false
                        hasTrackedHunkCounts = false
                    }
                } else {
                    remainingOldLines = 0
                    remainingNewLines = 0
                    hasTrackedHunkCounts = false
                }
            } else if insideHunk && hasTrackedHunkCounts {
                switch kind {
                case .deletion:
                    if remainingOldLines > 0 { remainingOldLines -= 1 }
                case .addition:
                    if remainingNewLines > 0 { remainingNewLines -= 1 }
                case .context:
                    if !line.hasPrefix("\\ No newline") {
                        if remainingOldLines > 0 { remainingOldLines -= 1 }
                        if remainingNewLines > 0 { remainingNewLines -= 1 }
                    }
                case .fileHeader, .hunkHeader:
                    break
                }
                if remainingOldLines == 0 && remainingNewLines == 0 {
                    insideHunk = false
                    hasTrackedHunkCounts = false
                }
            }
        }
        return results
    }

    private static func parseHunkLineCounts(_ header: String) -> (oldCount: Int, newCount: Int)? {
        // Parse `@@ -oldStart[,oldCount] +newStart[,newCount] @@` with strict non-negative digit validation
        guard header.hasPrefix("@@ ") else { return nil }
        let afterOpen = header.dropFirst(3)
        guard let closeRange = afterOpen.range(of: " @@") else { return nil }
        let body = afterOpen[..<closeRange.lowerBound]
        let parts = body.split(separator: " ")
        guard parts.count >= 2, parts[0].hasPrefix("-"), parts[1].hasPrefix("+") else {
            return nil
        }
        func parseNonNegativeDigits(_ slice: Substring) -> Int? {
            guard !slice.isEmpty, slice.allSatisfy({ $0.isASCII && $0.isNumber }) else {
                return nil
            }
            return Int(slice)
        }
        func parseCount(_ token: Substring) -> Int? {
            let rangeStr = token.dropFirst()
            if let comma = rangeStr.firstIndex(of: ",") {
                let startPart = rangeStr[..<comma]
                let countPart = rangeStr[rangeStr.index(after: comma)...]
                guard parseNonNegativeDigits(startPart) != nil else { return nil }
                return parseNonNegativeDigits(countPart)
            }
            return parseNonNegativeDigits(rangeStr) != nil ? 1 : nil
        }
        guard let oldCount = parseCount(parts[0]),
              let newCount = parseCount(parts[1]),
              oldCount >= 0,
              newCount >= 0
        else {
            return nil
        }
        return (oldCount, newCount)
    }

    private static func isFileHeaderPlus(_ line: String) -> Bool {
        line.hasPrefix("+++ ") || line.hasPrefix("+++\t") || line == "+++"
    }

    private static func isFileHeaderMinus(_ line: String) -> Bool {
        line.hasPrefix("--- ") || line.hasPrefix("---\t") || line == "---"
    }
}

/// Monochrome/danger resolution classification for inline approval cards (`PHIL-02`, `PHIL-03`, Audit-N2 P1-1).
/// Approved/resolved states stay calm neutral ink; denied states use danger tint (never green).
public enum ThreadApprovalResolutionTone: Sendable, Equatable {
    case neutralResolved
    case dangerDenied

    public static func classify(resolutionLabel: String) -> ThreadApprovalResolutionTone {
        let lower = resolutionLabel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.contains("den")
            || lower.contains("reject")
            || lower.contains("declin")
            || lower.contains("cancel")
        {
            return .dangerDenied
        }
        return .neutralResolved
    }
}

/// Indented markdown bullet list item preserving nesting depth (`indentLevel == 0` is top-level).
public struct MarkdownListItem: Sendable, Equatable, Hashable {
    public let indentLevel: Int
    public let text: String

    public init(indentLevel: Int, text: String) {
        self.indentLevel = max(0, indentLevel)
        self.text = text
    }
}

/// Indented markdown ordered list item preserving both nesting depth and item number.
public struct MarkdownOrderedListItem: Sendable, Equatable, Hashable {
    public let indentLevel: Int
    public let number: Int
    public let text: String

    public init(indentLevel: Int, number: Int, text: String) {
        self.indentLevel = max(0, indentLevel)
        self.number = number
        self.text = text
    }
}

public enum MarkdownBlock: Identifiable, Sendable, Equatable {
    case heading(id: Int, level: Int, text: String)
    case paragraph(id: Int, text: String)
    case codeBlock(id: Int, language: String?, code: String)
    case bulletList(id: Int, items: [String])
    case blockquote(id: Int, text: String)
    case orderedList(id: Int, startIndex: Int, items: [String])
    case nestedBulletList(id: Int, items: [MarkdownListItem])
    case nestedOrderedList(id: Int, items: [MarkdownOrderedListItem])
    case table(id: Int, headers: [String], rows: [[String]])
    case horizontalRule(id: Int)

    public var id: Int {
        switch self {
        case .heading(let id, _, _),
             .paragraph(let id, _),
             .codeBlock(let id, _, _),
             .bulletList(let id, _),
             .blockquote(let id, _),
             .orderedList(let id, _, _),
             .nestedBulletList(let id, _),
             .nestedOrderedList(let id, _),
             .table(let id, _, _),
             .horizontalRule(let id):
            return id
        }
    }
}

/// Deterministic inline markdown token spans (`DESIGN.md §9`, Audit-N2 P0-2).
public enum MarkdownInlineSpan: Sendable, Equatable {
    case text(String)
    case bold(String)
    case italic(String)
    case boldItalic(String)
    case strikethrough(String)
    case inlineCode(String)
    case link(label: String, urlString: String)
    case boldLink(label: String, urlString: String)
    case threadReference(label: String, urlString: String)
}

/// Bounded thread-safe LRU cache for parsed inline markdown spans with O(1) incremental
/// prefix-extension support so rich streaming paragraphs (e.g. `**start**` + 1,000 word tokens)
/// never reparse from index 0 on every token chunk (C-Gate R3 P1).
private final class InlineMarkdownLRUCache: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var storage: [String: [MarkdownInlineSpan]] = [:]
    private var order: [String] = []
    private var lastKey: String = ""
    private var lastSpans: [MarkdownInlineSpan] = []
    private var hits: Int = 0
    private var misses: Int = 0

    init(capacity: Int = 256) {
        self.capacity = max(32, capacity)
    }

    /// Byte-identical raw UTF-8 prefix check (C `memcmp`, immune to Unicode NFD/NFC canonical-equivalence
    /// byte-length mismatch so NFD `한` never matches NFC `한` with the wrong UTF-8 offset).
    private static func hasByteIdenticalUTF8Prefix(_ string: String, prefix: String) -> Bool {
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
                        case .bold, .italic, .boldItalic, .strikethrough, .inlineCode:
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
            // Fast path 3: settled LRU cache hit (for static message blocks on scroll/re-render)
            if let value = storage[key] {
                hits += 1
                lastKey = key
                lastSpans = value
                if let idx = order.firstIndex(of: key), idx != order.count - 1 {
                    order.remove(at: idx)
                    order.append(key)
                }
                return value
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
        if storage[key] != nil {
            storage[key] = value
            if let idx = order.firstIndex(of: key) {
                order.remove(at: idx)
                order.append(key)
            }
            return
        }
        storage[key] = value
        order.append(key)
        if order.count > capacity {
            let evicted = order.removeFirst()
            storage.removeValue(forKey: evicted)
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        lock.withLock { (hits, misses, storage.count) }
    }

    func reset() {
        lock.withLock {
            storage.removeAll()
            order.removeAll()
            lastKey = ""
            lastSpans = []
            hits = 0
            misses = 0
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
    private static let allowedSchemes: Set<String> = ["http", "https", "mailto", "goat-thread"]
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

    /// Fast O(N) UTF-8 byte scan checking whether `source` contains any inline markdown trigger
    /// (`\`, `` ` ``, `[`, `~`, `*`, `_`, or `:` for URL schemes). Plain prose returns immediately
    /// without allocating `[Character]`.
    private static func containsInlineTriggerByte(_ source: String) -> Bool {
        for byte in source.utf8 {
            switch byte {
            case 0x5C, // '\'
                 0x60, // '`'
                 0x5B, // '['
                 0x7E, // '~'
                 0x2A, // '*'
                 0x5F, // '_'
                 0x3A: // ':' (for http://, https://, goat-thread://)
                return true
            default:
                continue
            }
        }
        return false
    }

    /// Conservative check for incremental suffix extension: rejects any byte that could close a prior
    /// link/bracket/paren or open a new inline span (`\`, `` ` ``, `[`, `]`, `(`, `)`, `~`, `*`, `_`, `:`).
    private static func containsSuffixBreakByte(_ suffix: Substring) -> Bool {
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

    private struct InlineStyle: OptionSet {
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

    private static func makeStyledSpan(_ text: String, style: InlineStyle) -> MarkdownInlineSpan {
        if style.contains(.strikethrough) { return .strikethrough(text) }
        if style.contains([.bold, .italic]) { return .boldItalic(text) }
        if style.contains(.bold) { return .bold(text) }
        if style.contains(.italic) { return .italic(text) }
        return .text(text)
    }

    private static func appendStyled(_ span: MarkdownInlineSpan, to spans: inout [MarkdownInlineSpan]) {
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

    private static func parseChars(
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

            // 1. Backslash escape for markdown punctuation
            if ch == "\\", index + 1 < count, isEscapablePunctuation(chars[index + 1]) {
                plainBuffer.append(chars[index + 1])
                index += 2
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

            // 8. Underscore bold __...__ (not intraword so snake_case stays intact)
            if !style.contains(.bold), ch == "_", index + 1 < count, chars[index + 1] == "_",
               (index == 0 || !isAlphanumeric(chars[index - 1]))
            {
                if let closeIdx = findClosingDelimiter(in: chars, from: index + 2, delimiter: ["_", "_"], linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 2,
                   (closeIdx + 2 >= count || !isAlphanumeric(chars[closeIdx + 2]))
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

            // 10. Underscore italic _..._ (not intraword so foo_bar_baz stays intact)
            if !style.contains(.italic), ch == "_",
               (index + 1 >= count || chars[index + 1] != "_"),
               (index == 0 || !isAlphanumeric(chars[index - 1]))
            {
                if let closeIdx = findSingleItalicClose(in: chars, from: index + 1, marker: "_", linkMatches: &linkMatches, counter: &counter),
                   closeIdx > index + 1,
                   (closeIdx + 1 >= count || !isAlphanumeric(chars[closeIdx + 1]))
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

    /// Strips matching outer emphasis delimiters from a Markdown link label (`[**bold**](url)` -> `("bold", true)`)
    /// so raw `**` / `__` / `***` markers never leak into rendered link text while preserving bold weight.
    private static func stripOuterEmphasisDelimiters(from raw: String) -> (label: String, isBold: Bool) {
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

    private static func isEscapablePunctuation(_ ch: Character) -> Bool {
        switch ch {
        case "\\", "`", "*", "_", "{", "}", "[", "]", "(", ")", "#", "+", "-", ".", "!", "~", "|":
            return true
        default:
            return false
        }
    }

    private static func isAlphanumeric(_ ch: Character) -> Bool {
        ch.isLetter || ch.isNumber
    }

    private static func findMatchingBackticks(in chars: [Character], from start: Int, count target: Int) -> Int? {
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
    private static func linkEndIndex(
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

    private static func findClosingDelimiter(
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

    private static func findSingleItalicClose(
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

        private static func closes(_ chars: [Character], open: Character, close: Character, stops: (Character) -> Bool,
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
    private static func parseBareURL(in chars: [Character], from start: Int) -> (url: String, nextIndex: Int)? {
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

    private static func extractLowercasedScheme(from urlString: String) -> String? {
        guard let colonRange = urlString.range(of: ":") else { return nil }
        let scheme = String(urlString[..<colonRange.lowerBound]).lowercased()
        return scheme.isEmpty ? nil : scheme
    }

    private static func bareThreadDisplayLabel(from urlString: String) -> String {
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

/// Bounded thread-safe LRU cache eliminating redundant O(N) markdown block reparsing on `@MainActor`.
private final class MarkdownBlockLRUCache: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    // Card field names and file actions depend on exact JSON spelling. Reusing a
    // canonically equivalent String key can substitute another message's payload.
    private struct Source: Hashable {
        let text: String
        static func == (lhs: Self, rhs: Self) -> Bool {
            lhs.text.utf8.elementsEqual(rhs.text.utf8)
        }
        func hash(into hasher: inout Hasher) {
            hasher.combine(text)
        }
    }
    private var storage: [Source: [MarkdownBlock]] = [:]
    private var order: [Source] = []
    private var hits: Int = 0
    private var misses: Int = 0

    init(capacity: Int = 128) {
        self.capacity = max(16, capacity)
    }

    func get(_ text: String) -> [MarkdownBlock]? {
        let key = Source(text: text)
        return lock.withLock {
            guard let value = storage[key] else {
                misses += 1
                return nil
            }
            hits += 1
            if let idx = order.firstIndex(of: key), idx != order.count - 1 {
                order.remove(at: idx)
                order.append(key)
            }
            return value
        }
    }

    func set(_ text: String, value: [MarkdownBlock]) {
        let key = Source(text: text)
        lock.withLock {
            if storage[key] != nil {
                storage[key] = value
                if let idx = order.firstIndex(of: key) {
                    order.remove(at: idx)
                    order.append(key)
                }
                return
            }
            storage[key] = value
            order.append(key)
            if order.count > capacity {
                let evicted = order.removeFirst()
                storage.removeValue(forKey: evicted)
            }
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        lock.withLock { (hits, misses, storage.count) }
    }

    func reset() {
        lock.withLock {
            storage.removeAll()
            order.removeAll()
            hits = 0
            misses = 0
        }
    }
}

/// Deterministic O(N) block markdown parser supporting H1–H6 headings, variable-length nested code fences,
/// bullet & nested bullet lists, ordered & nested ordered lists, blockquotes, bounded GFM pipe tables
/// (with cell-amplification caps and `\|` escape support), horizontal rules, and paragraphs.
public enum MarkdownBlockParser {
    /// Hard safety limits preventing sparse-row × wide-header table amplification DoS (C-Gate P0).
    public static let maxTableColumns: Int = 32
    public static let maxTableRows: Int = 200
    public static let maxTableTotalCells: Int = 2_000

    private static let cache = MarkdownBlockLRUCache(capacity: 128)

    public static func parse(_ source: String) -> [MarkdownBlock] {
        parse(source, startingBlockID: 0)
    }

    /// Cached entry point used by SwiftUI views to avoid reparsing unchanged markdown on re-render.
    public static func parseCached(_ source: String) -> [MarkdownBlock] {
        parseCached(source, preserveSoftBreaks: true)
    }

    /// `preserveSoftBreaks: false` joins a paragraph's single line breaks with a space, as RN's FileMarkdownPreview does by
    /// omitting `preserveSoftBreaks`; a hard break (two trailing spaces or a trailing backslash) stays a line break. The thread
    /// feed keeps soft breaks (the default).
    public static func parseCached(_ source: String, preserveSoftBreaks: Bool) -> [MarkdownBlock] {
        let key = preserveSoftBreaks ? source : "\u{0}joined-soft-breaks\u{0}" + source
        if let cached = cache.get(key) {
            return cached
        }
        let parsed = parse(source, startingBlockID: 0, preserveSoftBreaks: preserveSoftBreaks)
        cache.set(key, value: parsed)
        return parsed
    }

    /// Primes the block cache (used when a streaming turn finalizes so the completed message transition is 0ms).
    public static func primeCache(source: String, blocks: [MarkdownBlock]) {
        guard !source.isEmpty else { return }
        cache.set(source, value: blocks)
    }

    internal static func cacheStats() -> (hits: Int, misses: Int, count: Int) {
        cache.stats()
    }

    internal static func resetCacheForTesting() {
        cache.reset()
    }

    /// Splits a markdown buffer into a stable completed prefix (all blocks before the last blank-line
    /// boundary outside open code fences) and the active trailing tail.
    public static func splitStablePrefixAndTail(_ source: String) -> (stablePrefix: String, tail: String) {
        guard !source.isEmpty else { return ("", "") }
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var openFenceChar: Character?
        var openFenceLen: Int = 0
        var lastSafeSplitLineIndex: Int?

        for (i, rawLine) in lines.enumerated() {
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
            if let fenceChar = openFenceChar {
                if isClosingFence(rawLine, char: fenceChar, minLength: openFenceLen) {
                    openFenceChar = nil
                    openFenceLen = 0
                }
                continue
            }
            if let fence = parseOpeningFence(rawLine) {
                openFenceChar = fence.char
                openFenceLen = fence.length
                continue
            }
            if trimmed.isEmpty && i + 1 < lines.count {
                lastSafeSplitLineIndex = i
            }
        }

        guard let splitIdx = lastSafeSplitLineIndex else {
            return ("", normalized)
        }
        let prefix = lines[0...splitIdx].joined(separator: "\n")
        let tail = lines[(splitIdx + 1)...].joined(separator: "\n")
        return (prefix, tail)
    }

    /// Returns `true` ONLY when `text` is a single line that is NOT a block construct and CANNOT
    /// become a heading (`#..######`), code fence (`` ``` `` / `~~~`), blockquote (`>`), list
    /// (`- ` / `* ` / `+ ` / `1. `), horizontal rule (`---` / `***` / `___`), or table (`|`) as
    /// subsequent same-line characters arrive. Recognizes rich inline starters like `**start**`
    /// and `` `code` `` as unambiguous paragraphs while keeping split prefixes (`#`, `-`, `1`, `` ` ``)
    /// ambiguous so they reclassify accurately.
    internal static func isUnambiguouslyPlainSingleLine(_ text: String) -> Bool {
        guard !text.isEmpty, !text.contains("\n"), !text.contains("\r"), !text.contains("|") else {
            return false
        }
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        guard let first = trimmed.first else { return false }
        // Reject already-valid block starters
        if parseOpeningFence(text) != nil
            || parseATXHeading(trimmed) != nil
            || isHorizontalRule(trimmed)
            || trimmed.hasPrefix(">")
            || parseBulletListItem(text) != nil
            || parseOrderedListItem(text) != nil
        {
            return false
        }
        // Reject partial block-starter prefixes that could still complete into a block on the same line
        switch first {
        case "#":
            // Only ambiguous while the entire trimmed prefix is 1..6 hashes (e.g. "#", "##")
            return !(trimmed.count <= 6 && trimmed.allSatisfy { $0 == "#" })
        case "`", "~":
            // Only ambiguous while the entire trimmed prefix is backticks/tildes (e.g. "`", "``", "~", "~~")
            return !trimmed.allSatisfy { $0 == first }
        case "-", "*", "_":
            // Only ambiguous while composed solely of HR/bullet marker chars + spaces (e.g. "-", "--", "**")
            return !trimmed.allSatisfy { $0 == first || $0 == " " || $0 == "\t" }
        case "+":
            // Only ambiguous when lone "+" (could become "+ ")
            return trimmed.count > 1
        case ">", "|":
            return false
        default:
            if first.isNumber {
                // Only ambiguous while prefix is digits optionally followed by "." (e.g. "1", "12", "1.")
                let digits = trimmed.prefix { $0.isNumber }
                let rest = trimmed.dropFirst(digits.count)
                return !(digits.count <= 9 && (rest.isEmpty || rest == "."))
            }
            return true
        }
    }

    public static func parse(_ source: String, startingBlockID: Int, preserveSoftBreaks: Bool = true) -> [MarkdownBlock] {
        guard !source.isEmpty else { return [] }
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var blocks: [MarkdownBlock] = []
        var nextID = startingBlockID
        var index = 0

        func makeID() -> Int {
            defer { nextID += 1 }
            return nextID
        }

        while index < lines.count {
            let rawLine = lines[index]
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                index += 1
                continue
            }

            // 1. Variable-length fenced code block (``` / ```` / ~~~ / ~~~~)
            if let fence = parseOpeningFence(rawLine) {
                var codeLines: [String] = []
                index += 1
                while index < lines.count {
                    let candidate = lines[index]
                    if isClosingFence(candidate, char: fence.char, minLength: fence.length) {
                        index += 1
                        break
                    }
                    codeLines.append(candidate)
                    index += 1
                }
                blocks.append(
                    .codeBlock(
                        id: makeID(),
                        language: fence.language,
                        code: codeLines.joined(separator: "\n")
                    )
                )
                continue
            }

            // 2. ATX Heading (# .. ######)
            if let heading = parseATXHeading(trimmed) {
                blocks.append(.heading(id: makeID(), level: heading.level, text: heading.text))
                index += 1
                continue
            }

            // 3. Horizontal rule (---, ***, ___) — check before bullet list so "* * *" isn't parsed as bullet
            if isHorizontalRule(trimmed) {
                blocks.append(.horizontalRule(id: makeID()))
                index += 1
                continue
            }

            // 4. Bounded GFM Pipe Table (header row + delimiter row) with anti-amplification cap
            if index + 1 < lines.count,
               let headers = parseTableHeader(headerLine: rawLine, delimiterLine: lines[index + 1])
            {
                let tableStartIndex = index
                index += 2
                var rawRows: [[String]] = []
                var exceededBudget = headers.count > maxTableColumns
                var accumulatedCells = headers.count

                while index < lines.count {
                    let rowLine = lines[index]
                    let rowTrimmed = rowLine.trimmingCharacters(in: .whitespaces)
                    if rowTrimmed.isEmpty || !rowTrimmed.contains("|") {
                        break
                    }
                    if parseOpeningFence(rowLine) != nil || parseATXHeading(rowTrimmed) != nil || isHorizontalRule(rowTrimmed) {
                        break
                    }
                    if !exceededBudget {
                        if rawRows.count >= maxTableRows {
                            exceededBudget = true
                        } else {
                            let split = splitTableRow(rowTrimmed)
                            accumulatedCells += headers.count
                            if accumulatedCells > maxTableTotalCells {
                                exceededBudget = true
                            } else {
                                rawRows.append(Array(split.prefix(headers.count)))
                            }
                        }
                    }
                    index += 1
                }

                if exceededBudget {
                    let rawText = lines[tableStartIndex..<index].joined(separator: "\n")
                    blocks.append(.paragraph(id: makeID(), text: rawText))
                } else {
                    blocks.append(.table(id: makeID(), headers: headers, rows: rawRows))
                }
                continue
            }

            // 5. Blockquote (> ...)
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while index < lines.count {
                    let t = lines[index].trimmingCharacters(in: .whitespaces)
                    guard t.hasPrefix(">") else { break }
                    var stripped = String(t.dropFirst())
                    if stripped.hasPrefix(" ") {
                        stripped = String(stripped.dropFirst())
                    }
                    quoteLines.append(stripped)
                    index += 1
                }
                blocks.append(.blockquote(id: makeID(), text: quoteLines.joined(separator: "\n")))
                continue
            }

            // 6. Ordered list (1. ..., 2. ...) preserving indentation depth
            if let firstOrdered = parseOrderedListItem(rawLine) {
                var items: [MarkdownOrderedListItem] = [firstOrdered]
                index += 1
                while index < lines.count {
                    if let nextOrdered = parseOrderedListItem(lines[index]) {
                        items.append(nextOrdered)
                        index += 1
                    } else {
                        break
                    }
                }
                if items.allSatisfy({ $0.indentLevel == 0 }) {
                    blocks.append(.orderedList(id: makeID(), startIndex: firstOrdered.number, items: items.map(\.text)))
                } else {
                    blocks.append(.nestedOrderedList(id: makeID(), items: items))
                }
                continue
            }

            // 7. Bullet list (- , * , + ) with indentation preservation
            if let firstBullet = parseBulletListItem(rawLine) {
                var items: [MarkdownListItem] = [firstBullet]
                index += 1
                while index < lines.count {
                    let candidate = lines[index]
                    if isHorizontalRule(candidate.trimmingCharacters(in: .whitespaces)) {
                        break
                    }
                    if let nextBullet = parseBulletListItem(candidate) {
                        items.append(nextBullet)
                        index += 1
                    } else {
                        break
                    }
                }
                if items.allSatisfy({ $0.indentLevel == 0 }) {
                    blocks.append(.bulletList(id: makeID(), items: items.map(\.text)))
                } else {
                    blocks.append(.nestedBulletList(id: makeID(), items: items))
                }
                continue
            }

            // 8. Paragraph (preserves single line breaks)
            var paragraphLines: [String] = []
            while index < lines.count {
                let candidate = lines[index]
                let t = candidate.trimmingCharacters(in: .whitespaces)
                if t.isEmpty
                    || parseOpeningFence(candidate) != nil
                    || parseATXHeading(t) != nil
                    || isHorizontalRule(t)
                    || t.hasPrefix(">")
                    || parseBulletListItem(candidate) != nil
                    || parseOrderedListItem(candidate) != nil
                {
                    break
                }
                if index + 1 < lines.count,
                   parseTableHeader(headerLine: candidate, delimiterLine: lines[index + 1]) != nil
                {
                    break
                }
                paragraphLines.append(candidate)
                index += 1
            }
            blocks.append(.paragraph(id: makeID(), text: joinParagraph(paragraphLines, preserveSoftBreaks: preserveSoftBreaks)))
        }

        return blocks
    }

    /// A paragraph's lines: kept apart, or joined with a space except after a hard break (two trailing spaces or a backslash).
    static func joinParagraph(_ lines: [String], preserveSoftBreaks: Bool) -> String {
        guard !preserveSoftBreaks, lines.count > 1 else { return lines.joined(separator: "\n") }
        var text = ""
        for (index, line) in lines.enumerated() {
            if index == 0 { text = line; continue }
            let previous = lines[index - 1]
            let hardBreak = previous.hasSuffix("  ") || previous.hasSuffix("\\")
            text += (hardBreak ? "\n" : " ") + line.drop(while: { $0 == " " || $0 == "\t" })
        }
        return text
    }

    // MARK: - Block Line Classifiers

    internal static func parseOpeningFence(_ rawLine: String) -> (char: Character, length: Int, language: String?)? {
        guard let opener = FenceOpenerScan.parse(rawLine, indent: .threeSpaces, forbidden: "\n") else { return nil }
        let info = opener.info.trimmingCharacters(in: .whitespaces)
        if opener.hasInvalidBacktickInfo { return nil }
        return (opener.marker, opener.length, info.isEmpty ? nil : info)
    }

    internal static func isClosingFence(_ line: String, char: Character, minLength: Int) -> Bool {
        guard let fence = FenceOpenerScan.parse(line, indent: .threeSpaces) else { return false }
        return fence.closes(marker: char, length: minLength)
    }

    private static func parseATXHeading(_ trimmed: String) -> (level: Int, text: String)? {
        guard trimmed.hasPrefix("#") else { return nil }
        let hashes = trimmed.prefix { $0 == "#" }
        guard hashes.count >= 1 && hashes.count <= 6 else { return nil }
        let rest = trimmed.dropFirst(hashes.count)
        guard rest.hasPrefix(" ") else { return nil }
        let text = String(rest.dropFirst()).trimmingCharacters(in: .whitespaces)
        return (hashes.count, text)
    }

    private static func isHorizontalRule(_ trimmed: String) -> Bool {
        guard trimmed.count >= 3 else { return false }
        let nonSpace = trimmed.filter { $0 != " " && $0 != "\t" }
        guard nonSpace.count >= 3, let marker = nonSpace.first else { return false }
        guard marker == "-" || marker == "*" || marker == "_" else { return false }
        return nonSpace.allSatisfy { $0 == marker }
    }

    private static func leadingIndentCount(_ rawLine: String) -> (spaces: Int, contentStart: String.Index) {
        var spaces = 0
        var idx = rawLine.startIndex
        while idx < rawLine.endIndex {
            let c = rawLine[idx]
            if c == " " {
                spaces += 1
                idx = rawLine.index(after: idx)
            } else if c == "\t" {
                spaces += 2
                idx = rawLine.index(after: idx)
            } else {
                break
            }
        }
        return (spaces, idx)
    }

    private static func parseBulletListItem(_ rawLine: String) -> MarkdownListItem? {
        let (leadingSpaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        guard rest.hasPrefix("- ") || rest.hasPrefix("* ") || rest.hasPrefix("+ ") else {
            return nil
        }
        let text = String(rest.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        return MarkdownListItem(indentLevel: leadingSpaces / 2, text: text)
    }

    private static func parseOrderedListItem(_ rawLine: String) -> MarkdownOrderedListItem? {
        let (leadingSpaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        let digits = rest.prefix { $0.isNumber }
        guard !digits.isEmpty, digits.count <= 9, let num = Int(digits) else { return nil }
        let afterDigits = rest.dropFirst(digits.count)
        guard afterDigits.hasPrefix(". ") else { return nil }
        let text = String(afterDigits.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        return MarkdownOrderedListItem(indentLevel: leadingSpaces / 2, number: num, text: text)
    }

    private static func parseTableHeader(headerLine: String, delimiterLine: String) -> [String]? {
        let headerTrimmed = headerLine.trimmingCharacters(in: .whitespaces)
        let delimTrimmed = delimiterLine.trimmingCharacters(in: .whitespaces)
        guard headerTrimmed.contains("|"), delimTrimmed.contains("|") else { return nil }
        let headers = splitTableRow(headerTrimmed)
        let delims = splitTableRow(delimTrimmed)
        guard !headers.isEmpty, headers.count == delims.count else { return nil }
        for cell in delims {
            var s = cell.trimmingCharacters(in: .whitespaces)
            if s.hasPrefix(":") { s = String(s.dropFirst()) }
            if s.hasSuffix(":") { s = String(s.dropLast()) }
            guard s.count >= 1 && s.allSatisfy({ $0 == "-" }) else {
                return nil
            }
        }
        return headers
    }

    /// Splits a GFM table row on unescaped `|` while preserving `\|` inside cells (C-Gate P2).
    private static func splitTableRow(_ trimmedLine: String) -> [String] {
        var chars = Array(trimmedLine)
        if chars.first == "|" {
            chars.removeFirst()
        }
        if chars.last == "|" {
            var backslashes = 0
            var k = chars.count - 2
            while k >= 0 && chars[k] == "\\" {
                backslashes += 1
                k -= 1
            }
            if backslashes % 2 == 0 {
                chars.removeLast()
            }
        }

        var cells: [String] = []
        var current = ""
        var i = 0
        while i < chars.count {
            if chars[i] == "\\", i + 1 < chars.count, chars[i + 1] == "|" {
                current.append("|")
                i += 2
            } else if chars[i] == "|" {
                cells.append(current.trimmingCharacters(in: .whitespaces))
                current.removeAll(keepingCapacity: true)
                i += 1
            } else {
                current.append(chars[i])
                i += 1
            }
        }
        cells.append(current.trimmingCharacters(in: .whitespaces))
        return cells
    }
}
