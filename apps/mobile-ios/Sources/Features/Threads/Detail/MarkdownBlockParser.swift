import Foundation

/// Bounded thread-safe LRU cache shared across markdown parsers and Rust markdown bridges.
final class ThreadMarkdownBoundedCache<Key: Hashable & Sendable, Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var storage: [Key: (value: Value, stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var hits: Int = 0
    private var misses: Int = 0

    init(capacity: Int) { self.capacity = max(16, capacity) }

    func get(_ key: Key) -> Value? {
        lock.withLock {
            guard let entry = storage[key] else { misses += 1; return nil }
            hits += 1
            accessClock &+= 1
            storage[key] = (value: entry.value, stamp: accessClock)
            return entry.value
        }
    }

    func set(_ key: Key, value: Value) {
        lock.withLock {
            accessClock &+= 1
            storage[key] = (value: value, stamp: accessClock)
            if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: evicted)
            }
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) { lock.withLock { (hits, misses, storage.count) } }

    func reset() {
        lock.withLock {
            storage.removeAll()
            accessClock = 0
            hits = 0
            misses = 0
        }
    }

    func trimMemory() { lock.withLock { storage.removeAll() } }
}

private struct MarkdownBlockSourceKey: Hashable, Sendable {
    let text: String
    static func == (lhs: Self, rhs: Self) -> Bool { lhs.text.utf8.elementsEqual(rhs.text.utf8) }
    func hash(into hasher: inout Hasher) { hasher.combine(text) }
}

private struct MarkdownTableAlignmentKey: Hashable, Sendable {
    let headers: [String]
    let rows: [[String]]
}

/// Markdown blocks from the Rust core. Without the core the text is one paragraph.
public enum MarkdownBlockParser {
    /// Hard safety limits preventing sparse-row × wide-header table amplification DoS (C-Gate P0).
    public static let maxTableColumns: Int = 32
    public static let maxTableRows: Int = 200
    public static let maxTableTotalCells: Int = 2_000

    private static let cache = ThreadMarkdownBoundedCache<MarkdownBlockSourceKey, [MarkdownBlock]>(capacity: 128)
    private static let tableAlignmentCache = ThreadMarkdownBoundedCache<MarkdownTableAlignmentKey, [MarkdownTableAlignment]>(capacity: 256)

    public static func parse(_ source: String) -> [MarkdownBlock] {
        parse(source, startingBlockID: 0)
    }

    public static func parseCached(_ source: String) -> [MarkdownBlock] {
        parseCached(source, preserveSoftBreaks: true)
    }

    public static func parseCached(_ source: String, preserveSoftBreaks: Bool) -> [MarkdownBlock] {
        let key = MarkdownBlockSourceKey(text: preserveSoftBreaks ? source : "\u{0}joined-soft-breaks\u{0}" + source)
        if let cached = cache.get(key) { return cached }
        let parsed = parse(source, startingBlockID: 0, preserveSoftBreaks: preserveSoftBreaks)
        cache.set(key, value: parsed)
        return parsed
    }

    public static func cachedTableAlignments(headers: [String], rows: [[String]]) -> [MarkdownTableAlignment]? {
        tableAlignmentCache.get(MarkdownTableAlignmentKey(headers: headers, rows: rows))
    }

    public static func primeCache(source: String, blocks: [MarkdownBlock]) {
        guard !source.isEmpty else { return }
        cache.set(MarkdownBlockSourceKey(text: source), value: blocks)
    }

    internal static func cacheStats() -> (hits: Int, misses: Int, count: Int) { cache.stats() }

    internal static func resetCacheForTesting() {
        cache.reset()
        tableAlignmentCache.reset()
    }

    public static func trimMemory() {
        cache.trimMemory()
        tableAlignmentCache.reset()
        ThreadCodeHighlightCache.trimMemory()
    }

    public static func parse(_ source: String, startingBlockID: Int, preserveSoftBreaks: Bool = true) -> [MarkdownBlock] {
        parseWithTableAlignments(source, startingBlockID: startingBlockID, preserveSoftBreaks: preserveSoftBreaks).blocks
    }

    /// Extracts GFM column alignments for every valid emitted `.table` block in document order.
    public static func parseTableAlignments(in source: String) -> [[MarkdownTableAlignment]] {
        guard source.contains("|") else { return [] }
        let parsed = parseWithTableAlignments(source)
        return parsed.blocks.compactMap { block in
            guard case .table(let id, _, _) = block else { return nil }
            return parsed.alignmentsByBlockID[id]
        }
    }

    /// Single-pass parser returning both `[MarkdownBlock]` and per-block GFM table alignments.
    /// Production iOS delegates directly to Rust `markdown_ffi::parse_rich_markdown_with_options`.
    public static func parseWithTableAlignments(
        _ source: String,
        startingBlockID: Int = 0,
        preserveSoftBreaks: Bool = true
    ) -> (blocks: [MarkdownBlock], alignmentsByBlockID: [Int: [MarkdownTableAlignment]]) {
        guard !source.isEmpty else { return ([], [:]) }
        #if canImport(GoatClientCore)
        let rustParsed = RustRichMarkdownBridge.parseBlocksWithAlignmentsViaRustFFI(
            source,
            startingBlockID: startingBlockID,
            preserveSoftBreaks: preserveSoftBreaks
        )
        for block in rustParsed.blocks {
            if case .table(let id, let headers, let rows) = block,
               let alignments = rustParsed.alignmentsByBlockID[id]
            {
                tableAlignmentCache.set(MarkdownTableAlignmentKey(headers: headers, rows: rows), value: alignments)
            }
        }
        return rustParsed
        #else
        return ([.paragraph(id: startingBlockID, text: source)], [:])
        #endif
    }

    // MARK: - Streaming & Fence Helpers (Shared by `ThreadStreamingTailStore` & `RichBlockDetector`)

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

    /// Splits a markdown buffer into a stable completed prefix (all blocks before the last blank-line
    /// boundary outside open code fences, `<details>`, and display-math blocks) and the active trailing tail.
    public static func splitStablePrefixAndTail(_ source: String) -> (stablePrefix: String, tail: String) {
        guard !source.isEmpty else { return ("", "") }
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var openFence: (char: Character, len: Int)?
        var openDetailsDepth = 0
        var openMathCloser: String?
        var lastSafeSplit: Int?

        for (i, rawLine) in lines.enumerated() {
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
            if let fence = openFence {
                if isClosingFence(rawLine, char: fence.char, minLength: fence.len) { openFence = nil }
                continue
            }
            if let closer = openMathCloser {
                if trimmed.hasSuffix(closer) { openMathCloser = nil }
                continue
            }
            if let fence = parseOpeningFence(rawLine) { openFence = (fence.char, fence.length); continue }
            let lower = trimmed.lowercased()
            if openDetailsDepth > 0 || isDetailsOpenLine(trimmed) {
                if lower.contains("<details>") || lower.contains("<details ") { openDetailsDepth += 1 }
                if lower.contains("</details>") { openDetailsDepth = max(0, openDetailsDepth - 1) }
                continue
            }
            if trimmed.hasPrefix("$$") {
                if !trimmed.dropFirst(2).contains("$$") { openMathCloser = "$$" }
                continue
            }
            if trimmed.hasPrefix("\\[") {
                if !trimmed.dropFirst(2).contains("\\]") { openMathCloser = "\\]" }
                continue
            }
            if trimmed.isEmpty && i + 1 < lines.count { lastSafeSplit = i }
        }
        guard let splitIdx = lastSafeSplit else { return ("", normalized) }
        return (lines[0...splitIdx].joined(separator: "\n"), lines[(splitIdx + 1)...].joined(separator: "\n"))
    }

    internal static func isUnambiguouslyPlainSingleLine(_ text: String) -> Bool {
        guard !text.isEmpty, !text.contains("\n"), !text.contains("\r"), !text.contains("|") else { return false }
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        guard let first = trimmed.first else { return false }
        if parseOpeningFence(text) != nil || isDetailsOpenLine(trimmed) || isDisplayMathStartLine(trimmed)
            || parseATXHeading(trimmed) != nil || isHorizontalRule(trimmed) || trimmed.hasPrefix(">")
            || parseBulletListItem(text) != nil || parseOrderedListItem(text) != nil
        {
            return false
        }
        switch first {
        case "<", "$", "\\", ">", "|": return false
        case "#": return !(trimmed.count <= 6 && trimmed.allSatisfy { $0 == "#" })
        case "`", "~": return !trimmed.allSatisfy { $0 == first }
        case "-", "*", "_": return !trimmed.allSatisfy { $0 == first || $0 == " " || $0 == "\t" }
        case "+": return trimmed.count > 1
        default:
            if first.isNumber {
                let digits = trimmed.prefix { $0.isNumber }
                let rest = trimmed.dropFirst(digits.count)
                return !(digits.count <= 9 && (rest.isEmpty || rest == "."))
            }
            return true
        }
    }

    private static func isDetailsOpenLine(_ trimmed: String) -> Bool {
        let lower = trimmed.lowercased()
        return lower.hasPrefix("<details>") || lower.hasPrefix("<details ")
    }

    private static func isDisplayMathStartLine(_ trimmed: String) -> Bool {
        trimmed.hasPrefix("$$") || trimmed.hasPrefix("\\[")
    }

    private static func parseATXHeading(_ trimmed: String) -> (level: Int, text: String)? {
        guard trimmed.hasPrefix("#") else { return nil }
        let hashes = trimmed.prefix { $0 == "#" }
        guard (1...6).contains(hashes.count) else { return nil }
        let rest = trimmed.dropFirst(hashes.count)
        guard rest.hasPrefix(" ") else { return nil }
        return (hashes.count, String(rest.dropFirst()).trimmingCharacters(in: .whitespaces))
    }

    private static func isHorizontalRule(_ trimmed: String) -> Bool {
        let nonSpace = trimmed.filter { $0 != " " && $0 != "\t" }
        guard nonSpace.count >= 3, let marker = nonSpace.first, marker == "-" || marker == "*" || marker == "_" else {
            return false
        }
        return nonSpace.allSatisfy { $0 == marker }
    }

    private static func leadingIndentCount(_ rawLine: String) -> (spaces: Int, contentStart: String.Index) {
        var spaces = 0
        var idx = rawLine.startIndex
        while idx < rawLine.endIndex {
            let c = rawLine[idx]
            if c == " " { spaces += 1 } else if c == "\t" { spaces += 2 } else { break }
            idx = rawLine.index(after: idx)
        }
        return (spaces, idx)
    }

    private static func parseBulletListItem(_ rawLine: String) -> MarkdownListItem? {
        let (spaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        guard rest.hasPrefix("- ") || rest.hasPrefix("* ") || rest.hasPrefix("+ ") else { return nil }
        return MarkdownListItem(indentLevel: spaces / 2, text: String(rest.dropFirst(2)).trimmingCharacters(in: .whitespaces))
    }

    private static func parseOrderedListItem(_ rawLine: String) -> MarkdownOrderedListItem? {
        let (spaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        let digits = rest.prefix { $0.isNumber }
        guard !digits.isEmpty, digits.count <= 9, let num = Int(digits) else { return nil }
        let afterDigits = rest.dropFirst(digits.count)
        guard afterDigits.hasPrefix(". ") else { return nil }
        return MarkdownOrderedListItem(indentLevel: spaces / 2, number: num, text: String(afterDigits.dropFirst(2)).trimmingCharacters(in: .whitespaces))
    }
}
