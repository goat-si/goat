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

/// Deterministic block markdown parser facade.
/// Routes production parsing through Rust `markdown_ffi` (`RustRichMarkdownBridge`) under `#if canImport(GoatClientCore)`,
/// keeping a compact headless SwiftPM fallback ONLY when `GoatClientCore` is absent.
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
        return fallbackParseWithTableAlignments(source, startingBlockID: startingBlockID, preserveSoftBreaks: preserveSoftBreaks)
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

    // MARK: - Headless SwiftPM Fallback (Compiled ONLY when `GoatClientCore` is absent)

    #if !canImport(GoatClientCore)
    private static func fallbackParseWithTableAlignments(
        _ source: String,
        startingBlockID: Int,
        preserveSoftBreaks: Bool
    ) -> (blocks: [MarkdownBlock], alignmentsByBlockID: [Int: [MarkdownTableAlignment]]) {
        let lines = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var blocks: [MarkdownBlock] = []
        var alignmentsByBlockID: [Int: [MarkdownTableAlignment]] = [:]
        var nextID = startingBlockID
        var index = 0
        func makeID() -> Int { defer { nextID += 1 }; return nextID }

        while index < lines.count {
            let rawLine = lines[index]
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty { index += 1; continue }

            if let fence = parseOpeningFence(rawLine) {
                var codeLines: [String] = []
                index += 1
                while index < lines.count {
                    if isClosingFence(lines[index], char: fence.char, minLength: fence.length) { index += 1; break }
                    codeLines.append(lines[index]); index += 1
                }
                blocks.append(.codeBlock(id: makeID(), language: fence.language, code: codeLines.joined(separator: "\n")))
                continue
            }
            if let details = parseDetailsBlock(lines: lines, startIndex: index) {
                blocks.append(.details(id: makeID(), summary: details.summary, body: details.body, initiallyOpen: details.initiallyOpen))
                if !details.trailing.isEmpty { blocks.append(.paragraph(id: makeID(), text: details.trailing)) }
                index = details.nextIndex; continue
            }
            if let math = parseDisplayMathBlock(lines: lines, startIndex: index) {
                blocks.append(.mathBlock(id: makeID(), latex: math.latex))
                index = math.nextIndex; continue
            }
            if let heading = parseATXHeading(trimmed) {
                blocks.append(.heading(id: makeID(), level: heading.level, text: heading.text))
                index += 1; continue
            }
            if isHorizontalRule(trimmed) {
                blocks.append(.horizontalRule(id: makeID())); index += 1; continue
            }
            if index + 1 < lines.count,
               let parsedHeader = parseTableHeaderWithAlignments(headerLine: rawLine, delimiterLine: lines[index + 1])
            {
                let headers = parsedHeader.headers, tableStart = index
                index += 2
                var rawRows: [[String]] = []
                var exceeded = headers.count > maxTableColumns, cells = headers.count
                while index < lines.count {
                    let rowLine = lines[index], rowTrimmed = rowLine.trimmingCharacters(in: .whitespaces)
                    if rowTrimmed.isEmpty || !rowTrimmed.contains("|")
                        || parseOpeningFence(rowLine) != nil || parseATXHeading(rowTrimmed) != nil || isHorizontalRule(rowTrimmed) { break }
                    if !exceeded {
                        if rawRows.count >= maxTableRows || cells + headers.count > maxTableTotalCells { exceeded = true }
                        else { cells += headers.count; rawRows.append(Array(splitTableRow(rowTrimmed).prefix(headers.count))) }
                    }
                    index += 1
                }
                if exceeded {
                    blocks.append(.paragraph(id: makeID(), text: lines[tableStart..<index].joined(separator: "\n")))
                } else {
                    let id = makeID()
                    blocks.append(.table(id: id, headers: headers, rows: rawRows))
                    alignmentsByBlockID[id] = parsedHeader.alignments
                    tableAlignmentCache.set(MarkdownTableAlignmentKey(headers: headers, rows: rawRows), value: parsedHeader.alignments)
                }
                continue
            }
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while index < lines.count {
                    let t = lines[index].trimmingCharacters(in: .whitespaces)
                    guard t.hasPrefix(">") else { break }
                    let stripped = t.dropFirst()
                    quoteLines.append(String(stripped.hasPrefix(" ") ? stripped.dropFirst() : stripped))
                    index += 1
                }
                blocks.append(.blockquote(id: makeID(), text: quoteLines.joined(separator: "\n")))
                continue
            }
            if let firstOrdered = parseOrderedListItem(rawLine) {
                var items = [firstOrdered]; index += 1
                while index < lines.count, let next = parseOrderedListItem(lines[index]) { items.append(next); index += 1 }
                blocks.append(items.allSatisfy({ $0.indentLevel == 0 })
                    ? .orderedList(id: makeID(), startIndex: firstOrdered.number, items: items.map(\.text))
                    : .nestedOrderedList(id: makeID(), items: items))
                continue
            }
            if let firstBullet = parseBulletListItem(rawLine) {
                var items = [firstBullet]; index += 1
                while index < lines.count, !isHorizontalRule(lines[index].trimmingCharacters(in: .whitespaces)),
                      let next = parseBulletListItem(lines[index]) { items.append(next); index += 1 }
                blocks.append(items.allSatisfy({ $0.indentLevel == 0 })
                    ? .bulletList(id: makeID(), items: items.map(\.text))
                    : .nestedBulletList(id: makeID(), items: items))
                continue
            }
            var paragraphLines: [String] = []
            while index < lines.count {
                let candidate = lines[index], t = candidate.trimmingCharacters(in: .whitespaces)
                if !paragraphLines.isEmpty {
                    if t.isEmpty || parseOpeningFence(candidate) != nil
                        || (isDetailsOpenLine(t) && parseDetailsBlock(lines: lines, startIndex: index) != nil)
                        || (isDisplayMathStartLine(t) && parseDisplayMathBlock(lines: lines, startIndex: index) != nil)
                        || parseATXHeading(t) != nil || isHorizontalRule(t) || t.hasPrefix(">")
                        || parseBulletListItem(candidate) != nil || parseOrderedListItem(candidate) != nil
                        || (index + 1 < lines.count && parseTableHeaderWithAlignments(headerLine: candidate, delimiterLine: lines[index + 1]) != nil)
                    { break }
                }
                paragraphLines.append(candidate); index += 1
            }
            blocks.append(.paragraph(id: makeID(), text: joinParagraph(paragraphLines, preserveSoftBreaks: preserveSoftBreaks)))
        }
        return (blocks, alignmentsByBlockID)
    }

    private static func joinParagraph(_ lines: [String], preserveSoftBreaks: Bool) -> String {
        guard !preserveSoftBreaks, lines.count > 1 else { return lines.joined(separator: "\n") }
        var text = lines[0]
        for i in 1..<lines.count {
            let hardBreak = lines[i - 1].hasSuffix("  ") || lines[i - 1].hasSuffix("\\")
            text += (hardBreak ? "\n" : " ") + lines[i].drop(while: { $0 == " " || $0 == "\t" })
        }
        return text
    }

    private static let detailsTag = try? NSRegularExpression(pattern: #"(?i)<details\b[^>]*>|</details\s*>|(`+).*?\1(?!`)"#)

    /// The fold that opens at the start of the line, up to its own closing tag. Inner folds stay in the body, and tags in code
    /// do not count.
    private static func parseDetailsBlock(lines: [String], startIndex: Int) -> (summary: String, body: String, initiallyOpen: Bool, trailing: String, nextIndex: Int)? {
        let firstTrimmed = lines[startIndex].trimmingCharacters(in: .whitespaces)
        guard let detailsTag, isDetailsOpenLine(firstTrimmed), let openTagEnd = firstTrimmed.firstIndex(of: ">") else { return nil }
        let initiallyOpen = firstTrimmed[...openTagEnd].lowercased().contains(" open")
        var line = String(firstTrimmed[firstTrimmed.index(after: openTagEnd)...])
        var collected: [String] = []
        var depth = 1, cursor = startIndex
        var fence: (char: Character, length: Int)?
        while true {
            if let open = fence {
                if isClosingFence(line, char: open.char, minLength: open.length) { fence = nil }
            } else if cursor > startIndex, let open = parseOpeningFence(line) {
                fence = (open.char, open.length)
            } else {
                for match in detailsTag.matches(in: line, range: NSRange(line.startIndex..., in: line)) {
                    guard let range = Range(match.range, in: line), line[range].first == "<" else { continue }
                    depth += line[range].hasPrefix("</") ? -1 : 1
                    guard depth == 0 else { continue }
                    collected.append(String(line[..<range.lowerBound]))
                    let trailing = line[range.upperBound...].trimmingCharacters(in: .whitespaces)
                    let (summary, body) = splitSummary(collected.joined(separator: "\n"))
                    return (summary, body, initiallyOpen, trailing, cursor + 1)
                }
            }
            collected.append(line)
            cursor += 1
            guard cursor < lines.count else { return nil }
            line = lines[cursor]
        }
    }

    /// The fold's own summary and the rest. A summary after an inner fold's tag belongs to that inner fold.
    private static func splitSummary(_ inner: String) -> (summary: String, body: String) {
        var body = inner, summary = GoatL10n.sourceText("Details")
        let ownEnd = inner.range(of: #"(?i)<details\b"#, options: .regularExpression)?.lowerBound ?? inner.endIndex
        if let open = inner.range(of: #"(?is)<summary\b[^>]*>"#, options: .regularExpression, range: inner.startIndex..<ownEnd),
           let close = inner.range(of: "</summary>", options: .caseInsensitive, range: open.upperBound..<inner.endIndex) {
            let own = inner[open.upperBound..<close.lowerBound].trimmingCharacters(in: .whitespacesAndNewlines)
            if !own.isEmpty { summary = own }
            body.removeSubrange(open.lowerBound..<close.upperBound)
        }
        return (summary, body.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private static func parseDisplayMathBlock(lines: [String], startIndex: Int) -> (latex: String, nextIndex: Int)? {
        let trimmed = lines[startIndex].trimmingCharacters(in: .whitespaces)
        let (opener, closer): (String, String) = trimmed.hasPrefix("$$") ? ("$$", "$$") : (trimmed.hasPrefix("\\[") ? ("\\[", "\\]") : ("", ""))
        guard !opener.isEmpty else { return nil }
        let afterOpener = String(trimmed.dropFirst(opener.count))
        if let closeRange = afterOpener.range(of: closer), closeRange.lowerBound > afterOpener.startIndex {
            let latex = String(afterOpener[..<closeRange.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
            return latex.isEmpty ? nil : (latex, startIndex + 1)
        }
        var bodyLines: [String] = []
        let firstRem = afterOpener.trimmingCharacters(in: .whitespaces)
        if !firstRem.isEmpty { bodyLines.append(firstRem) }
        var cursor = startIndex + 1
        while cursor < lines.count {
            let t = lines[cursor].trimmingCharacters(in: .whitespaces)
            if t.hasSuffix(closer) {
                let prefix = String(t.dropLast(closer.count)).trimmingCharacters(in: .whitespaces)
                if !prefix.isEmpty { bodyLines.append(prefix) }
                let latex = bodyLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                return latex.isEmpty ? nil : (latex, cursor + 1)
            }
            bodyLines.append(lines[cursor]); cursor += 1
        }
        return nil
    }

    private static func parseTableHeaderWithAlignments(headerLine: String, delimiterLine: String) -> (headers: [String], alignments: [MarkdownTableAlignment])? {
        let hTrim = headerLine.trimmingCharacters(in: .whitespaces), dTrim = delimiterLine.trimmingCharacters(in: .whitespaces)
        guard hTrim.contains("|"), dTrim.contains("|") else { return nil }
        let headers = splitTableRow(hTrim), delims = splitTableRow(dTrim)
        guard !headers.isEmpty, headers.count == delims.count else { return nil }
        var alignments: [MarkdownTableAlignment] = []
        for cell in delims {
            var s = cell.trimmingCharacters(in: .whitespaces)
            let lead = s.hasPrefix(":"), trail = s.hasSuffix(":")
            if lead { s.removeFirst() }; if trail, !s.isEmpty { s.removeLast() }
            guard !s.isEmpty, s.allSatisfy({ $0 == "-" }) else { return nil }
            alignments.append(lead && trail ? .center : (trail ? .trailing : .leading))
        }
        return (headers, alignments)
    }

    private static func splitTableRow(_ trimmedLine: String) -> [String] {
        var chars = Array(trimmedLine)
        if chars.first == "|" { chars.removeFirst() }
        if chars.last == "|" {
            var bs = 0, k = chars.count - 2
            while k >= 0 && chars[k] == "\\" { bs += 1; k -= 1 }
            if bs % 2 == 0 { chars.removeLast() }
        }
        var cells: [String] = [], current = "", i = 0, openTicks = 0
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0; while i + run < chars.count, chars[i + run] == "`" { run += 1 }
                openTicks = openTicks == 0 ? run : (run == openTicks ? 0 : openTicks)
                current.append(contentsOf: chars[i..<(i + run)]); i += run
            } else if openTicks == 0, chars[i] == "\\", i + 1 < chars.count, chars[i + 1] == "|" {
                current.append("|"); i += 2
            } else if openTicks == 0, chars[i] == "|" {
                cells.append(current.trimmingCharacters(in: .whitespaces)); current.removeAll(keepingCapacity: true); i += 1
            } else { current.append(chars[i]); i += 1 }
        }
        cells.append(current.trimmingCharacters(in: .whitespaces))
        return cells
    }
    #endif
}
