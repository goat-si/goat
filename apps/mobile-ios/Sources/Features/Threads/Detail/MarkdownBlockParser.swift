import Foundation

/// Bounded thread-safe LRU cache eliminating duplicated cache boilerplate across markdown parsers.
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

/// Deterministic O(N) block markdown parser supporting H1–H6 headings, variable-length nested code fences,
/// bullet & nested bullet lists, ordered & nested ordered lists, blockquotes, bounded GFM pipe tables
/// (with cell-amplification caps and `\|` escape support), horizontal rules, and paragraphs.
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

    /// Cached entry point used by SwiftUI views to avoid reparsing unchanged markdown on re-render.
    public static func parseCached(_ source: String) -> [MarkdownBlock] {
        parseCached(source, preserveSoftBreaks: true)
    }

    /// `preserveSoftBreaks: false` joins a paragraph's single line breaks with a space, as RN's FileMarkdownPreview does by
    /// omitting `preserveSoftBreaks`; a hard break (two trailing spaces or a trailing backslash) stays a line break. The thread
    /// feed keeps soft breaks (the default).
    public static func parseCached(_ source: String, preserveSoftBreaks: Bool) -> [MarkdownBlock] {
        let key = MarkdownBlockSourceKey(text: preserveSoftBreaks ? source : "\u{0}joined-soft-breaks\u{0}" + source)
        if let cached = cache.get(key) {
            return cached
        }
        let parsed = parse(source, startingBlockID: 0, preserveSoftBreaks: preserveSoftBreaks)
        cache.set(key, value: parsed)
        return parsed
    }

    /// Looks up GFM column alignments recorded when this table was parsed (works on both direct markdown
    /// and `precomputedBlocks` surfaces such as streaming replies, GOAT Bot, and Files previews).
    public static func cachedTableAlignments(
        headers: [String],
        rows: [[String]]
    ) -> [MarkdownTableAlignment]? {
        tableAlignmentCache.get(MarkdownTableAlignmentKey(headers: headers, rows: rows))
    }

    /// Primes the block cache (used when a streaming turn finalizes so the completed message transition is 0ms).
    public static func primeCache(source: String, blocks: [MarkdownBlock]) {
        guard !source.isEmpty else { return }
        cache.set(MarkdownBlockSourceKey(text: source), value: blocks)
    }

    internal static func cacheStats() -> (hits: Int, misses: Int, count: Int) {
        cache.stats()
    }

    internal static func resetCacheForTesting() {
        cache.reset()
        tableAlignmentCache.reset()
    }

    public static func trimMemory() {
        cache.trimMemory()
        tableAlignmentCache.reset()
    }

    /// Splits a markdown buffer into a stable completed prefix (all blocks before the last blank-line
    /// boundary outside open code fences, `<details>`, and display-math blocks) and the active trailing tail.
    public static func splitStablePrefixAndTail(_ source: String) -> (stablePrefix: String, tail: String) {
        guard !source.isEmpty else { return ("", "") }
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var openFenceChar: Character?
        var openFenceLen: Int = 0
        var openDetailsDepth: Int = 0
        var openMathCloser: String?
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
            if let mathCloser = openMathCloser {
                if trimmed.hasSuffix(mathCloser) {
                    openMathCloser = nil
                }
                continue
            }
            if let fence = parseOpeningFence(rawLine) {
                openFenceChar = fence.char
                openFenceLen = fence.length
                continue
            }
            let lower = trimmed.lowercased()
            if openDetailsDepth > 0 || isDetailsOpenLine(trimmed) {
                if lower.contains("<details>") || lower.contains("<details ") {
                    openDetailsDepth += 1
                }
                if lower.contains("</details>") {
                    openDetailsDepth = max(0, openDetailsDepth - 1)
                }
                continue
            }
            if trimmed.hasPrefix("$$") {
                let after = trimmed.dropFirst(2)
                if !after.contains("$$") {
                    openMathCloser = "$$"
                }
                continue
            }
            if trimmed.hasPrefix("\\[") {
                let after = trimmed.dropFirst(2)
                if !after.contains("\\]") {
                    openMathCloser = "\\]"
                }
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
            || isDetailsOpenLine(trimmed)
            || isDisplayMathStartLine(trimmed)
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
        case "<", "$", "\\":
            return false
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
        parseWithTableAlignments(source, startingBlockID: startingBlockID, preserveSoftBreaks: preserveSoftBreaks).blocks
    }

    /// Single-pass parser returning both `[MarkdownBlock]` and per-block GFM table alignments (keyed by block ID),
    /// skipping `<details>` bodies, fenced code blocks, and budget-exceeded tables identically to `parse(...)`.
    public static func parseWithTableAlignments(
        _ source: String,
        startingBlockID: Int = 0,
        preserveSoftBreaks: Bool = true
    ) -> (blocks: [MarkdownBlock], alignmentsByBlockID: [Int: [MarkdownTableAlignment]]) {
        guard !source.isEmpty else { return ([], [:]) }
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        var blocks: [MarkdownBlock] = []
        var alignmentsByBlockID: [Int: [MarkdownTableAlignment]] = [:]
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

            // 1b. Collapsible <details><summary>...</summary>...</details> block (`P0-04`)
            if let details = parseDetailsBlock(lines: lines, startIndex: index) {
                blocks.append(
                    .details(
                        id: makeID(),
                        summary: details.summary,
                        body: details.body,
                        initiallyOpen: details.initiallyOpen
                    )
                )
                index = details.nextIndex
                continue
            }

            // 1c. Display LaTeX math block ($$...$$ or \[...\]) (`P0-04`)
            if let math = parseDisplayMathBlock(lines: lines, startIndex: index) {
                blocks.append(.mathBlock(id: makeID(), latex: math.latex))
                index = math.nextIndex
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
               let parsedHeader = parseTableHeaderWithAlignments(headerLine: rawLine, delimiterLine: lines[index + 1])
            {
                let headers = parsedHeader.headers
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
                    let tableID = makeID()
                    blocks.append(.table(id: tableID, headers: headers, rows: rawRows))
                    alignmentsByBlockID[tableID] = parsedHeader.alignments
                    tableAlignmentCache.set(
                        MarkdownTableAlignmentKey(headers: headers, rows: rawRows),
                        value: parsedHeader.alignments
                    )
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

            // 8. Paragraph (preserves single line breaks; always consumes at least one line so unclosed
            // `<details>` / `$$` / `\[` during streaming or truncation can NEVER infinite-loop).
            var paragraphLines: [String] = []
            while index < lines.count {
                let candidate = lines[index]
                let t = candidate.trimmingCharacters(in: .whitespaces)
                if !paragraphLines.isEmpty {
                    if t.isEmpty
                        || parseOpeningFence(candidate) != nil
                        || (isDetailsOpenLine(t) && parseDetailsBlock(lines: lines, startIndex: index) != nil)
                        || (isDisplayMathStartLine(t) && parseDisplayMathBlock(lines: lines, startIndex: index) != nil)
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
                }
                paragraphLines.append(candidate)
                index += 1
            }
            blocks.append(.paragraph(id: makeID(), text: joinParagraph(paragraphLines, preserveSoftBreaks: preserveSoftBreaks)))
        }

        return (blocks, alignmentsByBlockID)
    }

}
