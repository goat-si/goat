import Foundation
import Observation

/// One searchable conversation message (jump target ID + visible text).
public struct ConversationFindEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let text: String

    public init(id: String, text: String) {
        self.id = id
        self.text = text
    }

    public init(message: ThreadMessageItem) {
        self.id = message.id
        self.text = message.role == .user ? ThreadUserMessageText.plain(message.quotedText.body) : message.body
    }
}

/// One occurrence of a search query inside a conversation message, in conversation order.
public struct ConversationFindMatch: Identifiable, Sendable, Equatable, Hashable {
    public let entryId: String
    public let occurrence: Int
    /// Extended grapheme cluster offset in `plain`.
    public let offset: Int
    /// Extended grapheme cluster length in `plain`.
    public let length: Int
    public let plain: String

    public var id: String { "\(entryId)#\(occurrence)" }

    public init(
        entryId: String,
        occurrence: Int,
        offset: Int,
        length: Int,
        plain: String
    ) {
        self.entryId = entryId
        self.occurrence = occurrence
        self.offset = offset
        self.length = length
        self.plain = plain
    }
}

/// Single-line contextual excerpt around a match for the find bar.
public struct ConversationFindExcerpt: Sendable, Equatable {
    public let before: String
    public let match: String
    public let after: String

    public init(before: String, match: String, after: String) {
        self.before = before
        self.match = match
        self.after = after
    }
}

/// Pagination metadata when a conversation still has unloaded older history.
public struct ConversationFindOlderHistory: Sendable, Equatable {
    public let hasMore: Bool
    public let isLoading: Bool

    public init(hasMore: Bool, isLoading: Bool = false) {
        self.hasMore = hasMore
        self.isLoading = isLoading
    }
}

/// Thread-safe bounded plain-text cache matching RN `PLAIN_CACHE_LIMIT = 2000`.
private final class PlainTextBoundedCache: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var values: [String: String] = [:]
    private var insertionOrder: [String] = []

    init(capacity: Int) {
        self.capacity = max(1, capacity)
    }

    func get(_ key: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return values[key]
    }

    func set(_ key: String, value: String) {
        lock.lock()
        defer { lock.unlock() }
        if values[key] == nil {
            insertionOrder.append(key)
        }
        values[key] = value
        if insertionOrder.count > capacity {
            let overflow = insertionOrder.count - capacity
            for evicted in insertionOrder.prefix(overflow) {
                values.removeValue(forKey: evicted)
            }
            insertionOrder.removeFirst(overflow)
        }
    }

    func clear() {
        lock.lock()
        defer { lock.unlock() }
        values.removeAll()
        insertionOrder.removeAll()
    }

    func count() -> Int {
        lock.lock()
        defer { lock.unlock() }
        return values.count
    }
}

/// Pure, deterministic conversation find engine matching RN `conversationFindMatches.ts`
/// and `packages/goat2-client/src/shared/threadSearch.ts`.
public enum ConversationFindEngine {
    public static let defaultExcerptRadius: Int = 32
    public static let plainCacheLimit: Int = 2_000

    private static let plainCache = PlainTextBoundedCache(capacity: plainCacheLimit)

    public static func trimMemory() {
        plainCache.clear()
    }

    internal static func plainCacheCountForTesting() -> Int {
        plainCache.count()
    }
    private static let fenceRegex = try? NSRegularExpression(pattern: #"(?m)^[ \t]*(?:```|~~~)[^\n]*(?:\n|$)"#)
    private static let headingQuoteRegex = try? NSRegularExpression(pattern: #"(?m)^[ \t]{0,3}(?:#{1,6}[ \t]+|>[ \t]?)"#)
    private static let emphasisRegex = try? NSRegularExpression(pattern: #"\*\*|__|~~|`"#)
    private static let whitespaceRegex = try? NSRegularExpression(pattern: #"\s+"#)

    /// Strips lightweight markdown chrome so search matches what the reader sees (cached up to 2,000 messages).
    public static func plainFindText(_ markdown: String) -> String {
        guard !markdown.isEmpty else { return "" }
        if let cached = plainCache.get(markdown) {
            return cached
        }
        var text = InlineMarkScanner.strip(markdown)
        text = replacing(text, regex: fenceRegex, with: "")
        // RN's image and link patterns (conversationFindMatches.ts:41-42) as a scan (P19G-03).
        var reads = 0
        text = ConversationFindLinkStripper.stripImages(text, reads: &reads)
        text = ConversationFindLinkStripper.stripLinks(text, reads: &reads)
        text = replacing(text, regex: headingQuoteRegex, with: "")
        text = replacing(text, regex: emphasisRegex, with: "")
        plainCache.set(markdown, value: text)
        return text
    }

    /// Folds one extended grapheme cluster for case-insensitive, apostrophe-tolerant,
    /// Greek sigma / Turkish dotted-I / Unicode Hangul-safe matching without shifting offsets.
    public static func foldCharacter(_ character: Character) -> Character {
        switch character {
        case "\u{2018}", "\u{2019}":
            return "'"
        case "ς":
            return "σ"
        case "İ", "i\u{0307}", "I\u{0307}":
            return "i"
        default:
            let lowered = String(character).lowercased()
            if lowered == "i\u{0307}" {
                return "i"
            }
            if lowered.count == 1, let single = lowered.first {
                return single == "ς" ? "σ" : single
            }
            return character
        }
    }

    /// Returns non-overlapping character offsets of `query` in `text`.
    public static func findOccurrences(in text: String, query: String) -> [(offset: Int, length: Int)] {
        guard !text.isEmpty, !query.isEmpty else { return [] }
        let foldedText = Array(text).map(foldCharacter)
        let foldedQuery = Array(query).map(foldCharacter)
        let queryCount = foldedQuery.count
        guard queryCount > 0, foldedText.count >= queryCount else { return [] }

        var results: [(offset: Int, length: Int)] = []
        var cursor = 0
        let limit = foldedText.count - queryCount
        while cursor <= limit {
            var matched = true
            for idx in 0..<queryCount {
                if foldedText[cursor + idx] != foldedQuery[idx] {
                    matched = false
                    break
                }
            }
            if matched {
                results.append((offset: cursor, length: queryCount))
                cursor += queryCount
            } else {
                cursor += 1
            }
        }
        return results
    }

    /// Finds every occurrence of `query` across `entries` in conversation order.
    public static func findMatches(
        in entries: [ConversationFindEntry],
        query: String
    ) -> [ConversationFindMatch] {
        guard !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return []
        }

        var matches: [ConversationFindMatch] = []
        for entry in entries where !entry.text.isEmpty {
            let plain = plainFindText(entry.text)
            let occurrences = findOccurrences(in: plain, query: query)
            for (index, item) in occurrences.enumerated() {
                matches.append(
                    ConversationFindMatch(
                        entryId: entry.id,
                        occurrence: index,
                        offset: item.offset,
                        length: item.length,
                        plain: plain
                    )
                )
            }
        }
        return matches
    }

    /// Steps forward (`+1`) or backward (`-1`) across `count` matches with wrap-around at both ends.
    public static func stepIndex(current: Int, count: Int, delta: Int) -> Int {
        guard count > 0 else { return 0 }
        return (((current + delta) % count) + count) % count
    }

    /// Extracts a single-line contextual excerpt around `match`.
    public static func excerpt(
        for match: ConversationFindMatch,
        radius: Int = defaultExcerptRadius
    ) -> ConversationFindExcerpt {
        let characters = Array(match.plain)
        let total = characters.count
        let clampedRadius = max(0, radius)
        let matchStart = min(max(0, match.offset), total)
        let matchEnd = min(max(matchStart, match.offset + match.length), total)
        let start = max(0, matchStart - clampedRadius)
        let end = min(total, matchEnd + clampedRadius)

        func flatten(_ slice: ArraySlice<Character>) -> String {
            let raw = String(slice)
            return replacing(raw, regex: whitespaceRegex, with: " ")
        }

        let before = (start > 0 ? "…" : "") + flatten(characters[start..<matchStart])
        let highlighted = flatten(characters[matchStart..<matchEnd])
        let after = flatten(characters[matchEnd..<end]) + (end < total ? "…" : "")
        return ConversationFindExcerpt(before: before, match: highlighted, after: after)
    }

    private static func replacing(_ input: String, regex: NSRegularExpression?, with template: String) -> String {
        guard let regex else { return input }
        let range = NSRange(input.startIndex..<input.endIndex, in: input)
        return regex.stringByReplacingMatches(in: input, options: [], range: range, withTemplate: template)
    }
}

/// `@Observable` ViewModel owning in-thread conversation search state, match navigation,
/// wrap-around stepping, and deferred history-anchor resolution.
@Observable
@MainActor
public final class ConversationFindViewModel {
    public private(set) var isOpen: Bool
    public private(set) var openGeneration: Int = 0
    public var query: String {
        didSet {
            if query != oldValue {
                pendingStartEntryID = nil
                explicitSelection = nil
                revealedQuery = nil
                recomputeMatches()
            }
        }
    }
    public private(set) var entries: [ConversationFindEntry]
    public private(set) var matches: [ConversationFindMatch] = []
    public private(set) var activeIndex: Int = 0

    private var explicitSelection: (query: String, entryId: String, occurrence: Int)?
    private var pendingStartEntryID: String?
    private var revealedQuery: String?

    public init(
        entries: [ConversationFindEntry] = [],
        initialQuery: String = "",
        isOpen: Bool = true
    ) {
        self.entries = entries
        self.query = initialQuery
        self.isOpen = isOpen
        recomputeMatches()
    }

    public convenience init(
        messages: [ThreadMessageItem],
        initialQuery: String = "",
        isOpen: Bool = true
    ) {
        self.init(
            entries: messages.filter { !$0.body.isEmpty }.map(ConversationFindEntry.init(message:)),
            initialQuery: initialQuery,
            isOpen: isOpen
        )
    }

    public var hasQuery: Bool {
        !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var activeMatch: ConversationFindMatch? {
        guard matches.indices.contains(activeIndex) else { return nil }
        return matches[activeIndex]
    }

    public var activeExcerpt: ConversationFindExcerpt? {
        activeMatch.map { ConversationFindEngine.excerpt(for: $0) }
    }

    /// Human-readable match counter (`"3 of 12"`, `"0 of 0"`, or `""` when query is empty).
    public var counterLabel: String {
        guard hasQuery else { return "" }
        guard !matches.isEmpty else { return "0 of 0" }
        return "\(activeIndex + 1) of \(matches.count)"
    }

    /// Compact slash counter (`"3/12"`, `"0/0"`, or `""` when query is empty).
    public var compactCounterLabel: String {
        guard hasQuery else { return "" }
        guard !matches.isEmpty else { return "0/0" }
        return "\(activeIndex + 1)/\(matches.count)"
    }

    public func statusMessage(hasOlderHistory: Bool, locale: Locale = GoatL10n.activeLocale) -> String? {
        guard hasQuery, matches.isEmpty else { return nil }
        return hasOlderHistory
            ? FindL10n.noResultsInLoadedMessages(locale: locale)
            : FindL10n.noResults(locale: locale)
    }

    /// Returns the active match once per settled query when the view should auto-reveal it
    /// (skipped when a history-hit `startEntryID` owns the initial scroll jump).
    public func consumeAutoRevealIfNeeded() -> ConversationFindMatch? {
        guard hasQuery, let active = activeMatch else { return nil }
        guard revealedQuery != query else { return nil }
        revealedQuery = query
        if pendingStartEntryID != nil {
            return nil
        }
        return active
    }

    // MARK: - Actions

    public func open(initialQuery: String? = nil, startEntryID: String? = nil) {
        isOpen = true
        openGeneration += 1
        if let initialQuery {
            if initialQuery != query {
                query = initialQuery
            }
            pendingStartEntryID = startEntryID
            explicitSelection = nil
            revealedQuery = nil
            recomputeMatches()
        } else {
            pendingStartEntryID = startEntryID
            if startEntryID != nil {
                explicitSelection = nil
            }
            recomputeMatches()
        }
    }

    public func close() {
        isOpen = false
        query = ""
        explicitSelection = nil
        pendingStartEntryID = nil
        revealedQuery = nil
        matches = []
        activeIndex = 0
    }

    public func clearQuery() {
        query = ""
    }

    public func updateQuery(_ nextQuery: String) {
        query = nextQuery
    }

    /// Updates searchable messages. Retains a pending `startEntryID` until that history hit
    /// actually arrives in `nextEntries`, without letting default newest selection override it.
    public func updateEntries(_ nextEntries: [ConversationFindEntry]) {
        entries = nextEntries
        recomputeMatches()
    }

    @discardableResult
    public func stepNext() -> ConversationFindMatch? {
        step(by: 1)
    }

    @discardableResult
    public func stepPrevious() -> ConversationFindMatch? {
        step(by: -1)
    }

    @discardableResult
    public func selectMatch(at index: Int) -> ConversationFindMatch? {
        guard matches.indices.contains(index) else { return nil }
        pendingStartEntryID = nil
        activeIndex = index
        let match = matches[index]
        explicitSelection = (query: query, entryId: match.entryId, occurrence: match.occurrence)
        return match
    }

    @discardableResult
    private func step(by delta: Int) -> ConversationFindMatch? {
        guard !matches.isEmpty else { return nil }
        let nextIndex = ConversationFindEngine.stepIndex(
            current: activeIndex,
            count: matches.count,
            delta: delta
        )
        return selectMatch(at: nextIndex)
    }

    private func recomputeMatches() {
        let computed = ConversationFindEngine.findMatches(in: entries, query: query)
        matches = computed
        guard !computed.isEmpty else {
            activeIndex = 0
            return
        }

        if let anchor = explicitSelection,
           anchor.query == query,
           let preserved = computed.firstIndex(where: {
               $0.entryId == anchor.entryId && $0.occurrence == anchor.occurrence
           }) {
            activeIndex = preserved
            return
        }

        if let targetEntryID = pendingStartEntryID,
           let startIndex = computed.firstIndex(where: { $0.entryId == targetEntryID }) {
            activeIndex = startIndex
            let match = computed[startIndex]
            explicitSelection = (query: query, entryId: match.entryId, occurrence: match.occurrence)
            pendingStartEntryID = nil
            return
        }

        // Default to the newest match (nearest the bottom of a conversation), matching RN.
        // Do NOT set `explicitSelection` here so a pending history hit still wins when loaded.
        activeIndex = computed.count - 1
    }
}
