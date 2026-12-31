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

/// Inline Markdown from the Rust core. Without the core the text stays as written.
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
        guard !source.isEmpty else { return [] }
        #if canImport(GoatClientCore)
        if containsInlineTriggerByte(source) { return RustRichMarkdownBridge.parseInlineSpansViaRustFFI(source, preserveSoftBreaks: true) }
        #endif
        return [.text(source)]
    }
}
