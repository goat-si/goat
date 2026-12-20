import Foundation

/// Result of loading an earlier page of thread log lines (`HostFrame::Page` via `read_page`).
public struct ThreadHistoryPageResult: Sendable, Equatable {
    public let detail: ThreadDetailSnapshot
    public let loadedLineCount: Int
    public let hasMoreHistory: Bool
    public let oldestHistorySeq: UInt64?

    public init(
        detail: ThreadDetailSnapshot,
        loadedLineCount: Int,
        hasMoreHistory: Bool,
        oldestHistorySeq: UInt64?
    ) {
        self.detail = detail
        self.loadedLineCount = loadedLineCount
        self.hasMoreHistory = hasMoreHistory
        self.oldestHistorySeq = oldestHistorySeq
    }
}

/// Optional scroll-up history pagination & deferred-turn expansion capability matching RN
/// `loadEarlierHistory` / `read_page` (`before`, `limit`, `hasMore`), forwarded cleanly through
/// `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient` like `ThreadHistorySearchClient`.
public protocol ThreadHistoryPaginationClient: Sendable {
    var supportsThreadHistoryPagination: Bool { get }

    func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int
    ) async throws -> ThreadHistoryPageResult

    func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult?
}

public extension ThreadHistoryPaginationClient {
    func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult? {
        nil
    }
}

public enum ThreadHistoryPaginationClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) -> (any ThreadHistoryPaginationClient)? {
        guard let paginator = client as? any ThreadHistoryPaginationClient,
              paginator.supportsThreadHistoryPagination else {
            return nil
        }
        return paginator
    }
}

/// Deterministic perf counters for thread page JSON parsing and re-encoding on the hot path.
enum ThreadHistoryPagePerfCounters {
    private static let lock = NSLock()
    private nonisolated(unsafe) static var _jsonParseCount: Int = 0
    private nonisolated(unsafe) static var _jsonEncodeCount: Int = 0

    static var jsonParseCount: Int { lock.withLock { _jsonParseCount } }
    static var jsonEncodeCount: Int { lock.withLock { _jsonEncodeCount } }

    static func recordParse() { lock.withLock { _jsonParseCount &+= 1 } }
    static func recordEncode() { lock.withLock { _jsonEncodeCount &+= 1 } }

    static func resetForTesting() {
        lock.withLock {
            _jsonParseCount = 0
            _jsonEncodeCount = 0
        }
    }
}

/// Pre-parsed, seq-sorted `HostFrame::Page` representation passed directly from `ThreadHistoryPageStore`
/// into `projectThreadPage(lines:)` and `projectFeedSource(lines:)` so `read_page` never re-encodes
/// or re-parses JSON on the main thread.
struct ThreadParsedPage {
    let lines: [[String: Any]]
    let hasMore: Bool
    let oldestSeq: UInt64?
    let newestSeq: UInt64?
    let foldedTurns: [[String: Any]]?
    let providerSlashCommands: [ComposerProviderSlashCommand]
    let inheritedSegments: [[String: Any]]
    let inheritedNextCursor: [String: Any]?
    let inheritedStatus: String?

    init(
        lines: [[String: Any]],
        hasMore: Bool,
        oldestSeq: UInt64?,
        newestSeq: UInt64?,
        foldedTurns: [[String: Any]]?,
        providerSlashCommands: [ComposerProviderSlashCommand] = [],
        inheritedSegments: [[String: Any]] = [],
        inheritedNextCursor: [String: Any]? = nil,
        inheritedStatus: String? = nil
    ) {
        self.lines = lines
        self.hasMore = hasMore
        self.oldestSeq = oldestSeq
        self.newestSeq = newestSeq
        self.foldedTurns = foldedTurns
        self.providerSlashCommands = providerSlashCommands
        self.inheritedSegments = inheritedSegments
        self.inheritedNextCursor = inheritedNextCursor
        self.inheritedStatus = inheritedStatus
    }

    static var empty: ThreadParsedPage {
        ThreadParsedPage(
            lines: [],
            hasMore: false,
            oldestSeq: nil,
            newestSeq: nil,
            foldedTurns: nil,
            providerSlashCommands: [],
            inheritedSegments: [],
            inheritedNextCursor: nil,
            inheritedStatus: nil
        )
    }
}

/// Pure wire helpers for merging `HostFrame::Page` (`lines`, `hasMore`, `seq`) across scroll-up
/// pagination and live silent refreshes without losing previously loaded older turns.
public enum ThreadHistoryPageMerger {
    public static let defaultPageLimit: Int = 100
    public static let maxCachedLinesPerThread: Int = 800

    public struct PageMeta {
        public let lines: [[String: Any]]
        public let hasMore: Bool
        public let hasOwnMore: Bool
        public let oldestSeq: UInt64?
        public let newestSeq: UInt64?
        public let foldedTurns: [[String: Any]]?
        public let providerSlashCommands: [ComposerProviderSlashCommand]
        public let inheritedSegments: [[String: Any]]
        public let inheritedNextCursor: [String: Any]?
        public let inheritedStatus: String?

        public init(
            lines: [[String: Any]],
            hasMore: Bool,
            hasOwnMore: Bool? = nil,
            oldestSeq: UInt64?,
            newestSeq: UInt64?,
            foldedTurns: [[String: Any]]?,
            providerSlashCommands: [ComposerProviderSlashCommand] = [],
            inheritedSegments: [[String: Any]] = [],
            inheritedNextCursor: [String: Any]? = nil,
            inheritedStatus: String? = nil
        ) {
            self.lines = lines
            self.hasMore = hasMore
            self.hasOwnMore = hasOwnMore ?? hasMore
            self.oldestSeq = oldestSeq
            self.newestSeq = newestSeq
            self.foldedTurns = foldedTurns
            self.providerSlashCommands = providerSlashCommands
            self.inheritedSegments = inheritedSegments
            self.inheritedNextCursor = inheritedNextCursor
            self.inheritedStatus = inheritedStatus
        }
    }

    public static func extractPageMeta(from pageJSON: String?) -> PageMeta {
        guard let pageJSON, !pageJSON.isEmpty else {
            return PageMeta(lines: [], hasMore: false, oldestSeq: nil, newestSeq: nil, foldedTurns: nil)
        }
        ThreadHistoryPagePerfCounters.recordParse()
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) else {
            return PageMeta(
                lines: [], hasMore: false, hasOwnMore: false, oldestSeq: nil, newestSeq: nil,
                foldedTurns: nil, inheritedSegments: [], inheritedNextCursor: nil, inheritedStatus: nil
            )
        }
        let pageObj = (root["page"] as? [String: Any]) ?? root
        let lines = (pageObj["lines"] as? [[String: Any]])
            ?? (pageObj["items"] as? [[String: Any]])
            ?? []
        let hasMore = (pageObj["hasMore"] as? Bool)
            ?? (pageObj["has_more"] as? Bool)
            ?? (root["hasMore"] as? Bool)
            ?? (root["has_more"] as? Bool)
            ?? false
        let foldedTurns = (pageObj["foldedTurns"] as? [[String: Any]])
            ?? (root["foldedTurns"] as? [[String: Any]])
        let slashCommands = LiveGoatCoreClientProjections.extractProviderSlashCommands(from: root, lines: lines)
        let inheritedObj = (pageObj["inheritedHistory"] as? [String: Any])
            ?? (root["inheritedHistory"] as? [String: Any])
        let inheritedSegments = (inheritedObj?["segments"] as? [[String: Any]]) ?? []
        let inheritedNextCursor = inheritedObj?["nextCursor"] as? [String: Any]
        let inheritedStatus = (inheritedObj?["status"] as? String)?.lowercased()
        var oldestSeq: UInt64?
        var newestSeq: UInt64?
        for line in lines {
            guard let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) else { continue }
            if let currentMin = oldestSeq {
                if seq < currentMin { oldestSeq = seq }
            } else {
                oldestSeq = seq
            }
            if let currentMax = newestSeq {
                if seq > currentMax { newestSeq = seq }
            } else {
                newestSeq = seq
            }
        }
        let hasOwnMore = hasMore && (oldestSeq.map { $0 > 1 } ?? false)
        let hasInheritedMore = inheritedNextCursor != nil || inheritedStatus == "pending"
        let effectiveHasMore = hasOwnMore || hasInheritedMore
        return PageMeta(
            lines: lines,
            hasMore: effectiveHasMore,
            hasOwnMore: hasOwnMore,
            oldestSeq: oldestSeq,
            newestSeq: newestSeq,
            foldedTurns: foldedTurns,
            providerSlashCommands: slashCommands,
            inheritedSegments: inheritedSegments,
            inheritedNextCursor: inheritedNextCursor,
            inheritedStatus: inheritedStatus
        )
    }

    /// Merges older and newer `LogLine` arrays by `seq` (deduplicated, ascending order; newer wins on
    /// equal `seq` so refreshed lines carry latest fields). Caps at `maxLines`, keeping the newest tail
    /// if a single thread exceeds the memory budget.
    public static func mergeLines(
        older: [[String: Any]],
        newer: [[String: Any]],
        maxLines: Int = maxCachedLinesPerThread
    ) -> [[String: Any]] {
        var bySeq: [UInt64: [String: Any]] = [:]
        var unsequenced: [[String: Any]] = []
        var unsequencedIndexByID: [String: Int] = [:]
        bySeq.reserveCapacity(older.count + newer.count)
        func appendUnsequenced(_ line: [String: Any]) {
            if let id = ((line["id"] as? String) ?? (line["inputId"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !id.isEmpty
            {
                if let existingIdx = unsequencedIndexByID[id] {
                    unsequenced[existingIdx] = line
                } else {
                    unsequencedIndexByID[id] = unsequenced.count
                    unsequenced.append(line)
                }
            } else {
                unsequenced.append(line)
            }
        }
        for line in older {
            if let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) {
                bySeq[seq] = line
            } else {
                appendUnsequenced(line)
            }
        }
        for line in newer {
            if let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) {
                bySeq[seq] = line
            } else {
                appendUnsequenced(line)
            }
        }
        let sortedSeqs = bySeq.keys.sorted()
        var merged = sortedSeqs.compactMap { bySeq[$0] }
        merged.append(contentsOf: unsequenced)
        if merged.count > maxLines {
            merged = Array(merged.suffix(maxLines))
        }
        return merged
    }

    public static func encodeMergedPageJSON(
        lines: [[String: Any]],
        hasMore: Bool,
        threadID: String,
        foldedTurns: [[String: Any]]? = nil,
        inheritedSegments: [[String: Any]] = [],
        inheritedNextCursor: [String: Any]? = nil,
        inheritedStatus: String? = nil
    ) -> String? {
        ThreadHistoryPagePerfCounters.recordEncode()
        var payload: [String: Any] = [
            "type": "page",
            "threadId": threadID,
            "lines": lines,
            "hasMore": hasMore,
        ]
        if let foldedTurns, !foldedTurns.isEmpty {
            payload["foldedTurns"] = foldedTurns
        }
        if !inheritedSegments.isEmpty || inheritedNextCursor != nil {
            var inherited: [String: Any] = [
                "status": inheritedStatus ?? (inheritedNextCursor != nil ? "pending" : "resolved"),
                "segments": inheritedSegments,
            ]
            if let inheritedNextCursor {
                inherited["nextCursor"] = inheritedNextCursor
            }
            payload["inheritedHistory"] = inherited
        }
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    static func mergeInheritedSegments(
        older: [[String: Any]],
        newer: [[String: Any]]
    ) -> [[String: Any]] {
        guard !older.isEmpty else { return newer }
        guard !newer.isEmpty else { return older }
        var seen = Set<String>()
        var result: [[String: Any]] = []
        func key(for seg: [String: Any]) -> String {
            let tid = (seg["threadId"] as? String) ?? ""
            let epoch = (seg["epoch"] as? String) ?? ""
            let through = LiveGoatCoreClientProjections.uint64Value(seg["through"]) ?? 0
            return "\(tid)::\(epoch)::\(through)"
        }
        for seg in older + newer {
            let k = key(for: seg)
            if seen.insert(k).inserted {
                result.append(seg)
            }
        }
        return result
    }

    static func countSegmentLines(_ segments: [[String: Any]]) -> Int {
        segments.reduce(0) { acc, seg in
            let ctx = (seg["contextLines"] as? [[String: Any]])?.count ?? 0
            let lines = (seg["lines"] as? [[String: Any]])?.count ?? 0
            return acc + ctx + lines
        }
    }
}

/// Bounded thread-safe per-client instance cache holding merged `HostFrame::Page` lines so live
/// `refreshSilently()` updates never wipe out older pages loaded by scrolling up.
/// Owned per `LiveGoatCoreClient` instance (reclaimed automatically on `deinit`, zero global leaks).
final class ThreadHistoryPageStore: @unchecked Sendable {
    private struct Entry {
        var lines: [[String: Any]]
        var hasMore: Bool
        var hasOwnMore: Bool
        var oldestSeq: UInt64?
        var newestSeq: UInt64?
        var foldedTurns: [[String: Any]]?
        var providerSlashCommands: [ComposerProviderSlashCommand]
        var inheritedSegments: [[String: Any]]
        var inheritedNextCursor: [String: Any]?
        var inheritedStatus: String?

        var asParsedPage: ThreadParsedPage {
            ThreadParsedPage(
                lines: lines,
                hasMore: hasMore,
                oldestSeq: oldestSeq,
                newestSeq: newestSeq,
                foldedTurns: foldedTurns,
                providerSlashCommands: providerSlashCommands,
                inheritedSegments: inheritedSegments,
                inheritedNextCursor: inheritedNextCursor,
                inheritedStatus: inheritedStatus
            )
        }
    }

    private let lock = NSLock()
    private let maxThreads: Int
    private let maxLinesPerThread: Int
    private var entries: [String: Entry] = [:]
    private var order: [String] = []
    private var foldedTurnsByScopedThread: [String: [[String: Any]]] = [:]
    private var lastSavedBaselineSignature: [String: (seq: UInt64, byteCount: Int)] = [:]

    func shouldPersistBaseline(scopedThreadID: String, seq: UInt64, byteCount: Int) -> Bool {
        lock.withLock {
            if let prev = lastSavedBaselineSignature[scopedThreadID],
               prev.seq == seq,
               prev.byteCount == byteCount
            {
                return false
            }
            return true
        }
    }

    func recordPersistedBaseline(scopedThreadID: String, seq: UInt64, byteCount: Int) {
        lock.withLock {
            lastSavedBaselineSignature[scopedThreadID] = (seq: seq, byteCount: byteCount)
        }
    }

    init(maxThreads: Int = 16, maxLinesPerThread: Int = ThreadHistoryPageMerger.maxCachedLinesPerThread) {
        self.maxThreads = max(1, maxThreads)
        self.maxLinesPerThread = max(1, maxLinesPerThread)
    }

    private static func seqBounds(of lines: [[String: Any]]) -> (oldest: UInt64?, newest: UInt64?) {
        var oldest: UInt64?
        var newest: UInt64?
        for line in lines {
            guard let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) else { continue }
            if let curMin = oldest { if seq < curMin { oldest = seq } } else { oldest = seq }
            if let curMax = newest { if seq > curMax { newest = seq } } else { newest = seq }
        }
        return (oldest, newest)
    }

    /// Stores `foldedTurns` delivered on `HostFrame::ThreadCaughtUp` (`P0-10`) so subsequent
    /// `read_page` snapshots and `loadDeferredTurnWork` retain folded turn ranges.
    func recordFoldedTurns(scopedThreadID: String, foldedTurns: [[String: Any]]) {
        guard !scopedThreadID.isEmpty, !foldedTurns.isEmpty else { return }
        lock.withLock {
            foldedTurnsByScopedThread[scopedThreadID] = foldedTurns
            if var existing = entries[scopedThreadID] {
                existing.foldedTurns = foldedTurns
                entries[scopedThreadID] = existing
            }
        }
    }

    func inheritedPaginationState(scopedThreadID: String, beforeSeq: UInt64) -> (includeInherited: Bool, cursor: [String: Any]?) {
        lock.withLock {
            guard let entry = entries[scopedThreadID] else {
                return (beforeSeq <= 1, nil)
            }
            let ownExhausted = !entry.hasOwnMore && (entry.oldestSeq == nil || entry.oldestSeq! <= 1 || beforeSeq <= 1)
            let hasInherited = entry.inheritedNextCursor != nil || entry.inheritedStatus == "pending"
            if ownExhausted && hasInherited {
                return (true, entry.inheritedNextCursor)
            }
            return (beforeSeq <= 1, beforeSeq <= 1 ? entry.inheritedNextCursor : nil)
        }
    }

    /// Merges a freshly fetched latest tail page (`loadThreadDetail`) with any previously loaded older
    /// pages for this thread and returns pre-parsed, seq-sorted lines (ZERO JSON re-encoding).
    func mergeLatestPageParsed(
        scopedThreadID: String,
        pageJSON: String?
    ) -> ThreadParsedPage {
        let incoming = ThreadHistoryPageMerger.extractPageMeta(from: pageJSON)
        guard !incoming.lines.isEmpty || !incoming.inheritedSegments.isEmpty || incoming.inheritedNextCursor != nil else {
            return ThreadParsedPage(
                lines: [],
                hasMore: incoming.hasMore,
                oldestSeq: incoming.oldestSeq,
                newestSeq: incoming.newestSeq,
                foldedTurns: incoming.foldedTurns,
                providerSlashCommands: incoming.providerSlashCommands,
                inheritedSegments: incoming.inheritedSegments,
                inheritedNextCursor: incoming.inheritedNextCursor,
                inheritedStatus: incoming.inheritedStatus
            )
        }
        return lock.withLock {
            let caughtUpFolded = foldedTurnsByScopedThread[scopedThreadID]
            let next: Entry
            if let existing = entries[scopedThreadID],
               !existing.lines.isEmpty,
               Self.canContinuouslyMerge(existing: existing, incoming: incoming)
            {
                let merged = ThreadHistoryPageMerger.mergeLines(
                    older: existing.lines,
                    newer: incoming.lines,
                    maxLines: maxLinesPerThread
                )
                let (oldest, newest) = Self.seqBounds(of: merged)
                let carriesOlderHistory: Bool = {
                    guard let oldest, let incomingOldest = incoming.oldestSeq else { return false }
                    return oldest < incomingOldest
                }()
                let rawHasOwnMore = carriesOlderHistory ? existing.hasOwnMore : incoming.hasOwnMore
                let atCap = merged.count >= maxLinesPerThread
                let hasOwnMore = rawHasOwnMore && !atCap && (oldest.map { $0 > 1 } ?? false)
                let mergedSegments = ThreadHistoryPageMerger.mergeInheritedSegments(
                    older: existing.inheritedSegments,
                    newer: incoming.inheritedSegments
                )
                let nextCursor = existing.inheritedSegments.isEmpty
                    ? (incoming.inheritedNextCursor ?? existing.inheritedNextCursor)
                    : existing.inheritedNextCursor
                let nextStatus = existing.inheritedSegments.isEmpty
                    ? (incoming.inheritedStatus ?? existing.inheritedStatus)
                    : existing.inheritedStatus
                let hasInheritedMore = nextCursor != nil || nextStatus == "pending"
                next = Entry(
                    lines: merged,
                    hasMore: hasOwnMore || hasInheritedMore,
                    hasOwnMore: hasOwnMore,
                    oldestSeq: oldest,
                    newestSeq: newest,
                    foldedTurns: incoming.foldedTurns ?? existing.foldedTurns ?? caughtUpFolded,
                    providerSlashCommands: incoming.providerSlashCommands.isEmpty
                        ? existing.providerSlashCommands
                        : incoming.providerSlashCommands,
                    inheritedSegments: mergedSegments,
                    inheritedNextCursor: nextCursor,
                    inheritedStatus: nextStatus
                )
            } else {
                let sortedIncoming = LiveGoatCoreClientProjections.sortedEntriesBySeqAscending(incoming.lines)
                let bounded = sortedIncoming.count > maxLinesPerThread
                    ? Array(sortedIncoming.suffix(maxLinesPerThread))
                    : sortedIncoming
                let (oldest, newest) = Self.seqBounds(of: bounded)
                let atCap = bounded.count >= maxLinesPerThread
                let hasOwnMore = incoming.hasOwnMore && !atCap && (oldest.map { $0 > 1 } ?? false)
                let hasInheritedMore = incoming.inheritedNextCursor != nil || incoming.inheritedStatus == "pending"
                next = Entry(
                    lines: bounded,
                    hasMore: hasOwnMore || hasInheritedMore,
                    hasOwnMore: hasOwnMore,
                    oldestSeq: oldest,
                    newestSeq: newest,
                    foldedTurns: incoming.foldedTurns ?? caughtUpFolded,
                    providerSlashCommands: incoming.providerSlashCommands,
                    inheritedSegments: incoming.inheritedSegments,
                    inheritedNextCursor: incoming.inheritedNextCursor,
                    inheritedStatus: incoming.inheritedStatus
                )
            }
            storeLocked(scopedThreadID, entry: next)
            return next.asParsedPage
        }
    }

    func cachedParsedPage(scopedThreadID: String) -> ThreadParsedPage? {
        lock.withLock { entries[scopedThreadID]?.asParsedPage }
    }

    private func encodePage(_ page: ThreadParsedPage, rawThreadID: String) -> String? {
        ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: page.lines,
            hasMore: page.hasMore,
            threadID: rawThreadID,
            foldedTurns: page.foldedTurns,
            inheritedSegments: page.inheritedSegments,
            inheritedNextCursor: page.inheritedNextCursor,
            inheritedStatus: page.inheritedStatus
        )
    }

    func mergeLatestPage(
        scopedThreadID: String,
        rawThreadID: String,
        pageJSON: String?
    ) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let parsed = mergeLatestPageParsed(scopedThreadID: scopedThreadID, pageJSON: pageJSON)
        guard !parsed.lines.isEmpty || !parsed.inheritedSegments.isEmpty || parsed.inheritedNextCursor != nil else {
            return (pageJSON, parsed.hasMore, parsed.oldestSeq)
        }
        return (encodePage(parsed, rawThreadID: rawThreadID) ?? pageJSON, parsed.hasMore, parsed.oldestSeq)
    }

    /// Prepends an older page fetched via `read_page(before: beforeSeq, limit:)`, including ancestor
    /// `inheritedHistory` segments when a forked thread crosses past its own `seq == 1` (`P0-10`),
    /// returning pre-parsed lines directly without re-encoding JSON.
    func prependOlderPageParsed(
        scopedThreadID: String,
        requestedBeforeSeq: UInt64,
        olderPageJSON: String?,
        includedInherited: Bool = false
    ) -> (page: ThreadParsedPage, loadedLineCount: Int) {
        let older = ThreadHistoryPageMerger.extractPageMeta(from: olderPageJSON)
        return lock.withLock {
            let existing = entries[scopedThreadID]
            let existingLines = existing?.lines ?? []
            let existingSegments = existing?.inheritedSegments ?? []
            let previousOldest = existing?.oldestSeq ?? requestedBeforeSeq
            let merged = ThreadHistoryPageMerger.mergeLines(
                older: older.lines,
                newer: existingLines,
                maxLines: maxLinesPerThread
            )
            let mergedSegments = ThreadHistoryPageMerger.mergeInheritedSegments(
                older: older.inheritedSegments,
                newer: existingSegments
            )
            let (newOldest, newNewest) = Self.seqBounds(of: merged)
            let ownAdvanced: Bool = {
                guard let newOldest else { return false }
                return newOldest < requestedBeforeSeq && (existing?.oldestSeq == nil || newOldest < previousOldest)
            }()
            let prevInheritedCount = ThreadHistoryPageMerger.countSegmentLines(existingSegments)
            let nextInheritedCount = ThreadHistoryPageMerger.countSegmentLines(mergedSegments)
            let inheritedLoaded = max(0, nextInheritedCount - prevInheritedCount)
            let hitCap = merged.count >= maxLinesPerThread
            let hasOwnMore = ownAdvanced && !hitCap && older.hasOwnMore && (newOldest.map { $0 > 1 } ?? false)
            // When paging back own lines (`includedInherited == false`), the host omits `inheritedHistory`;
            // preserve any pending ancestor cursor/status until inherited history is actually queried.
            let preservesExistingInherited = !includedInherited
                && older.inheritedStatus == nil
                && older.inheritedNextCursor == nil
                && older.inheritedSegments.isEmpty
            let nextInheritedCursor = preservesExistingInherited
                ? existing?.inheritedNextCursor
                : older.inheritedNextCursor
            let nextInheritedStatus: String? = {
                if preservesExistingInherited { return existing?.inheritedStatus }
                if let explicit = older.inheritedStatus { return explicit }
                if nextInheritedCursor != nil { return "pending" }
                return mergedSegments.isEmpty ? existing?.inheritedStatus : "resolved"
            }()
            let hasInheritedMore = nextInheritedCursor != nil || nextInheritedStatus == "pending"
            let hasMore = hasOwnMore || hasInheritedMore
            let ownLoaded = ownAdvanced ? max(0, merged.count - existingLines.count) : 0
            let loadedCount = ownLoaded + inheritedLoaded
            let next = Entry(
                lines: merged,
                hasMore: hasMore,
                hasOwnMore: hasOwnMore,
                oldestSeq: newOldest,
                newestSeq: newNewest,
                foldedTurns: existing?.foldedTurns ?? older.foldedTurns ?? foldedTurnsByScopedThread[scopedThreadID],
                providerSlashCommands: (existing?.providerSlashCommands.isEmpty == false)
                    ? (existing?.providerSlashCommands ?? [])
                    : older.providerSlashCommands,
                inheritedSegments: mergedSegments,
                inheritedNextCursor: nextInheritedCursor,
                inheritedStatus: nextInheritedStatus
            )
            storeLocked(scopedThreadID, entry: next)
            return (next.asParsedPage, loadedCount)
        }
    }

    func prependOlderPage(
        scopedThreadID: String,
        rawThreadID: String,
        requestedBeforeSeq: UInt64,
        olderPageJSON: String?,
        includedInherited: Bool = false
    ) -> (mergedPageJSON: String?, loadedLineCount: Int, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let result = prependOlderPageParsed(
            scopedThreadID: scopedThreadID,
            requestedBeforeSeq: requestedBeforeSeq,
            olderPageJSON: olderPageJSON,
            includedInherited: includedInherited
        )
        return (encodePage(result.page, rawThreadID: rawThreadID), result.loadedLineCount, result.page.hasMore, result.page.oldestSeq)
    }

    /// Looks up the stored `(fromSeq, toSeq)` range for a deferred `foldedTurns` digest by `runID`.
    func deferredTurnRange(scopedThreadID: String, runID: String) -> (fromSeq: UInt64, toSeq: UInt64)? {
        lock.withLock {
            let digests = entries[scopedThreadID]?.foldedTurns ?? foldedTurnsByScopedThread[scopedThreadID]
            guard let digests else { return nil }
            for digest in digests {
                guard (digest["runId"] as? String)?.feedTrimmedNonEmpty == runID,
                      let fromSeq = LiveGoatCoreClientProjections.uint64Value(digest["fromSeq"]),
                      let toSeq = LiveGoatCoreClientProjections.uint64Value(digest["toSeq"]),
                      toSeq >= fromSeq else { continue }
                return (fromSeq, toSeq)
            }
            return nil
        }
    }

    /// Merges lines loaded for a deferred folded turn and removes its digest from `foldedTurns`,
    /// returning pre-parsed lines directly without JSON re-encoding.
    func mergeDeferredTurnPageParsed(
        scopedThreadID: String,
        runID: String,
        rangePageJSON: String?
    ) -> (page: ThreadParsedPage, loadedLineCount: Int) {
        let fetched = ThreadHistoryPageMerger.extractPageMeta(from: rangePageJSON)
        return lock.withLock {
            let existing = entries[scopedThreadID]
            let existingLines = existing?.lines ?? []
            let merged = ThreadHistoryPageMerger.mergeLines(
                older: fetched.lines,
                newer: existingLines,
                maxLines: maxLinesPerThread
            )
            let (oldest, newest) = Self.seqBounds(of: merged)
            let remainingFolded = (existing?.foldedTurns ?? foldedTurnsByScopedThread[scopedThreadID])?.filter {
                ($0["runId"] as? String)?.feedTrimmedNonEmpty != runID
            }
            if let remainingFolded, !remainingFolded.isEmpty {
                foldedTurnsByScopedThread[scopedThreadID] = remainingFolded
            } else {
                foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
            }
            let atCap = merged.count >= maxLinesPerThread
            let hasOwnMore = (existing?.hasOwnMore ?? false) && !atCap && (oldest.map { $0 > 1 } ?? false)
            let hasInheritedMore = existing?.inheritedNextCursor != nil || existing?.inheritedStatus == "pending"
            let next = Entry(
                lines: merged,
                hasMore: hasOwnMore || hasInheritedMore,
                hasOwnMore: hasOwnMore,
                oldestSeq: oldest,
                newestSeq: newest,
                foldedTurns: remainingFolded?.isEmpty == true ? nil : remainingFolded,
                providerSlashCommands: fetched.providerSlashCommands.isEmpty
                    ? (existing?.providerSlashCommands ?? [])
                    : fetched.providerSlashCommands,
                inheritedSegments: existing?.inheritedSegments ?? [],
                inheritedNextCursor: existing?.inheritedNextCursor,
                inheritedStatus: existing?.inheritedStatus
            )
            storeLocked(scopedThreadID, entry: next)
            return (next.asParsedPage, fetched.lines.count)
        }
    }

    func mergeDeferredTurnPage(
        scopedThreadID: String,
        rawThreadID: String,
        runID: String,
        rangePageJSON: String?
    ) -> (mergedPageJSON: String?, loadedLineCount: Int, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let result = mergeDeferredTurnPageParsed(
            scopedThreadID: scopedThreadID,
            runID: runID,
            rangePageJSON: rangePageJSON
        )
        return (encodePage(result.page, rawThreadID: rawThreadID), result.loadedLineCount, result.page.hasMore, result.page.oldestSeq)
    }

    func clearThread(_ scopedThreadID: String) {
        lock.withLock {
            entries.removeValue(forKey: scopedThreadID)
            foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
            lastSavedBaselineSignature.removeValue(forKey: scopedThreadID)
            order.removeAll { $0 == scopedThreadID }
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            entries = entries.filter { !$0.key.hasPrefix(prefix) }
            foldedTurnsByScopedThread = foldedTurnsByScopedThread.filter { !$0.key.hasPrefix(prefix) }
            lastSavedBaselineSignature = lastSavedBaselineSignature.filter { !$0.key.hasPrefix(prefix) }
            order.removeAll { $0.hasPrefix(prefix) }
        }
    }

    func clearAll() {
        lock.withLock {
            entries.removeAll()
            foldedTurnsByScopedThread.removeAll()
            lastSavedBaselineSignature.removeAll()
            order.removeAll()
        }
    }

    private static func canContinuouslyMerge(existing: Entry, incoming: ThreadHistoryPageMerger.PageMeta) -> Bool {
        guard let existingMax = existing.newestSeq,
              let incomingOldest = incoming.oldestSeq,
              let incomingNewest = incoming.newestSeq else {
            return false
        }
        // Discard stale cache if a rewind lowered newestSeq or a gap opened between existing tail and incoming tail.
        if incomingNewest < existingMax { return false }
        if incomingOldest > existingMax + 1 { return false }
        return true
    }

    private func storeLocked(_ key: String, entry: Entry) {
        entries[key] = entry
        order.removeAll { $0 == key }
        order.append(key)
        if order.count > maxThreads {
            let evicted = order.removeFirst()
            entries.removeValue(forKey: evicted)
        }
    }
}

extension LiveGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }

    struct ReadPageTarget {
        let transportEnvironmentID: String
        let wireThreadID: String
        let cacheScopedID: String
        let remoteMachineWire: [String: Any]?
    }

    /// Resolves `read_page` routing for both local threads and fleet-relayed `goat2-remote:<node>:<id>` threads
    /// matching Rust `ClientFrame::ReadPage` (`crates/goat2-host-ws/src/ws/connection/dispatch.rs:145-152`).
    func resolveReadPageTarget(threadID: String, machineID: String?) throws -> ReadPageTarget {
        let envID = try resolveEnvironmentID(explicit: machineID ?? HostScopedThreadID.environmentID(from: threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)

        if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped)
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID),
           let remoteNode = rec.remoteMachineNodeID
        {
            let name = Self.sanitizedReadPageMachineName(rec.remoteMachineName ?? remoteNode, fallback: remoteNode)
            return ReadPageTarget(
                transportEnvironmentID: rec.transportEnvironmentID,
                wireThreadID: rec.rawThreadID,
                cacheScopedID: scoped,
                remoteMachineWire: ["nodeId": remoteNode, "name": name]
            )
        }

        if let remote = Self.parseRemoteThreadPrefix(rawThreadID) {
            let knownName = lock.withLock {
                pairedMachines.values.first(where: { $0.nodeID == remote.nodeID })?.displayName
            } ?? frames.catalog.fleetPeer(nodeID: remote.nodeID)?.label
            let name = Self.sanitizedReadPageMachineName(knownName ?? remote.nodeID, fallback: remote.nodeID)
            return ReadPageTarget(
                transportEnvironmentID: envID,
                wireThreadID: remote.rawThreadID,
                cacheScopedID: scoped,
                remoteMachineWire: ["nodeId": remote.nodeID, "name": name]
            )
        }

        let isDirectlyPaired = lock.withLock { pairedMachines[envID] != nil }
        if !isDirectlyPaired, let peer = frames.catalog.fleetPeer(nodeID: envID) {
            let name = Self.sanitizedReadPageMachineName(peer.label, fallback: peer.nodeID)
            return ReadPageTarget(
                transportEnvironmentID: peer.transportEnvironmentID,
                wireThreadID: rawThreadID,
                cacheScopedID: scoped,
                remoteMachineWire: ["nodeId": peer.nodeID, "name": name]
            )
        }

        return ReadPageTarget(
            transportEnvironmentID: envID,
            wireThreadID: rawThreadID,
            cacheScopedID: scoped,
            remoteMachineWire: nil
        )
    }

    func buildReadPageParamsJSON(
        target: ReadPageTarget,
        before: UInt64,
        limit: Int,
        includeInherited: Bool = false,
        inheritedCursor: [String: Any]? = nil
    ) -> String {
        var params: [String: Any] = [
            "threadId": target.wireThreadID,
            "before": before,
            "limit": limit,
        ]
        if let machine = target.remoteMachineWire {
            params["machine"] = machine
        }
        if includeInherited || inheritedCursor != nil {
            params["includeInherited"] = true
        }
        if let inheritedCursor {
            params["inheritedCursor"] = inheritedCursor
        }
        return LiveGoatCoreClientProjections.encodeJSON(params)
    }

    static func parseRemoteThreadPrefix(_ value: String) -> (nodeID: String, rawThreadID: String)? {
        guard value.hasPrefix("goat2-remote:") else { return nil }
        let rest = value.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !nodeID.isEmpty, !inner.isEmpty else { return nil }
        return (nodeID, inner)
    }

    private static func sanitizedReadPageMachineName(_ candidate: String, fallback: String) -> String {
        let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }

    public func threadBaselineScopeKey(environmentID: String, threadID: String) -> String {
        if let cache = bridge as? any NativeThreadBaselineCacheBridge {
            return cache.threadBaselineScopeKey(environmentID: environmentID, threadID: threadID)
        }
        return "\(environmentID):\(threadID)"
    }

    public func loadPersistedThreadBaseline(
        environmentID: String,
        threadID: String
    ) throws -> NativeThreadBaselineRecord? {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return nil
        }
        return try cache.loadThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    public func savePersistedThreadBaseline(
        environmentID: String,
        threadID: String,
        seq: UInt64,
        payloadJSON: String,
        essential: Bool = false
    ) throws {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return
        }
        try cache.saveThreadBaseline(
            environmentID: environmentID,
            threadID: threadID,
            seq: seq,
            payloadJSON: payloadJSON,
            essential: essential
        )
    }

    public func removePersistedThreadBaseline(environmentID: String, threadID: String) throws {
        guard let cache = bridge as? any NativeThreadBaselineCacheBridge else {
            return
        }
        try cache.removeThreadBaseline(environmentID: environmentID, threadID: threadID)
    }

    private static let baselinePersistQueue = DispatchQueue(
        label: "si.goat.native.conversation-cache.baseline-persist",
        qos: .utility
    )

    private static func isValidBaselineEnvironmentID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !value.contains("\0")
            && !value.contains(":")
    }

    private static func isValidBaselineThreadID(_ value: String) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !value.contains("\0")
    }

    func mergeLatestPageParsedWithHistoryCache(
        scoped: String,
        pageJSON: String?
    ) -> ThreadParsedPage {
        let envID = HostScopedThreadID.environmentID(from: scoped)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: scoped)
        let hasValidScope = envID.map(Self.isValidBaselineEnvironmentID) == true
            && Self.isValidBaselineThreadID(rawThreadID)

        if let pageJSON, !pageJSON.isEmpty {
            let parsed = historyPages.mergeLatestPageParsed(
                scopedThreadID: scoped,
                pageJSON: pageJSON
            )
            if parsed.lines.isEmpty && parsed.inheritedSegments.isEmpty && parsed.inheritedNextCursor == nil {
                // Online empty page (e.g., after clear_session) must evict stale in-memory & persisted baselines.
                if pageJSON.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{") {
                    historyPages.clearThread(scoped)
                    if hasValidScope, let envID {
                        try? removePersistedThreadBaseline(environmentID: envID, threadID: rawThreadID)
                    }
                }
                return parsed
            }
            if hasValidScope, let envID, !parsed.lines.isEmpty {
                let seq = parsed.newestSeq ?? 0
                let byteCount = pageJSON.utf8.count
                if historyPages.shouldPersistBaseline(scopedThreadID: scoped, seq: seq, byteCount: byteCount) {
                    let persistWork: @Sendable () -> Void = { [weak self] in
                        guard let self else { return }
                        do {
                            try self.savePersistedThreadBaseline(
                                environmentID: envID,
                                threadID: rawThreadID,
                                seq: seq,
                                payloadJSON: pageJSON,
                                essential: false
                            )
                            self.historyPages.recordPersistedBaseline(
                                scopedThreadID: scoped,
                                seq: seq,
                                byteCount: byteCount
                            )
                        } catch {
                            GoatCoreLog.warning("ConversationCache.saveThreadBaseline skipped for \(scoped): \(error)")
                        }
                    }
                    if Thread.isMainThread {
                        Self.baselinePersistQueue.async(execute: persistWork)
                    } else {
                        persistWork()
                    }
                }
            }
            return parsed
        }

        if let envID {
            let isRevoked = lock.withLock { revokedEnvIDs.contains(envID) }
                || ((try? isNotesEnvironmentRevoked(environmentID: envID)) == true)
            if isRevoked {
                historyPages.clearEnvironment(envID)
                return .empty
            }
        }

        if let cached = historyPages.cachedParsedPage(scopedThreadID: scoped),
           !cached.lines.isEmpty || !cached.inheritedSegments.isEmpty
        {
            return cached
        }

        if hasValidScope, let envID {
            do {
                if let persisted = try loadPersistedThreadBaseline(environmentID: envID, threadID: rawThreadID),
                   !persisted.payloadJSON.isEmpty
                {
                    return historyPages.mergeLatestPageParsed(
                        scopedThreadID: scoped,
                        pageJSON: persisted.payloadJSON
                    )
                }
            } catch {
                GoatCoreLog.warning("ConversationCache.loadThreadBaseline failed for \(scoped): \(error)")
            }
        }
        return .empty
    }

    func mergeLatestPageWithHistoryCache(
        scoped: String,
        rawThreadID: String,
        pageJSON: String?
    ) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let parsed = mergeLatestPageParsedWithHistoryCache(scoped: scoped, pageJSON: pageJSON)
        guard !parsed.lines.isEmpty || !parsed.inheritedSegments.isEmpty || parsed.inheritedNextCursor != nil else {
            return (pageJSON, parsed.hasMore, parsed.oldestSeq)
        }
        let encoded = ThreadHistoryPageMerger.encodeMergedPageJSON(
            lines: parsed.lines,
            hasMore: parsed.hasMore,
            threadID: rawThreadID,
            foldedTurns: parsed.foldedTurns,
            inheritedSegments: parsed.inheritedSegments,
            inheritedNextCursor: parsed.inheritedNextCursor,
            inheritedStatus: parsed.inheritedStatus
        ) ?? pageJSON
        return (encoded, parsed.hasMore, parsed.oldestSeq)
    }

    public func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int = ThreadHistoryPageMerger.defaultPageLimit
    ) async throws -> ThreadHistoryPageResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let isOffline = lock.withLock { socketIDByEnv[target.transportEnvironmentID] == nil }
        if isOffline {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let cappedLimit = max(1, min(limit, 500))
        let inheritedState = historyPages.inheritedPaginationState(
            scopedThreadID: target.cacheScopedID,
            beforeSeq: beforeSeq
        )
        let params = buildReadPageParamsJSON(
            target: target,
            before: beforeSeq,
            limit: cappedLimit,
            includeInherited: inheritedState.includeInherited,
            inheritedCursor: inheritedState.cursor
        )
        let olderPageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: params
        )
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let merged = historyPages.prependOlderPageParsed(
            scopedThreadID: target.cacheScopedID,
            requestedBeforeSeq: beforeSeq,
            olderPageJSON: olderPageJSON,
            includedInherited: inheritedState.includeInherited
        )
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.transportEnvironmentID,
            rawThreadID: rawThreadID,
            wireThreadID: target.wireThreadID,
            scoped: target.cacheScopedID,
            isOffline: false,
            parsedPage: merged.page
        )
        return ThreadHistoryPageResult(
            detail: detail,
            loadedLineCount: merged.loadedLineCount,
            hasMoreHistory: merged.page.hasMore,
            oldestHistorySeq: merged.page.oldestSeq
        )
    }

    public func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard let range = historyPages.deferredTurnRange(scopedThreadID: target.cacheScopedID, runID: runID) else {
            return nil
        }
        let isOffline = lock.withLock { socketIDByEnv[target.transportEnvironmentID] == nil }
        if isOffline {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let span = range.toSeq >= range.fromSeq ? Int(min(500, range.toSeq - range.fromSeq + 1)) : ThreadHistoryPageMerger.defaultPageLimit
        let maxSafe = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        let before: UInt64 = range.toSeq < maxSafe ? range.toSeq + 1 : maxSafe
        let params = buildReadPageParamsJSON(target: target, before: before, limit: max(1, span))
        let rangePageJSON = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "read_page",
            paramsJSON: params
        )
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let merged = historyPages.mergeDeferredTurnPageParsed(
            scopedThreadID: target.cacheScopedID,
            runID: runID,
            rangePageJSON: rangePageJSON
        )
        let detail = try await buildThreadDetailSnapshot(
            environmentID: target.transportEnvironmentID,
            rawThreadID: rawThreadID,
            wireThreadID: target.wireThreadID,
            scoped: target.cacheScopedID,
            isOffline: false,
            parsedPage: merged.page
        )
        return ThreadHistoryPageResult(
            detail: detail,
            loadedLineCount: merged.loadedLineCount,
            hasMoreHistory: merged.page.hasMore,
            oldestHistorySeq: merged.page.oldestSeq
        )
    }

    func buildThreadDetailSnapshot(
        environmentID envID: String,
        rawThreadID: String,
        wireThreadID: String? = nil,
        scoped: String,
        isOffline: Bool,
        parsedPage: ThreadParsedPage
    ) async throws -> ThreadDetailSnapshot {
        let resolvedWireID = wireThreadID ?? rawThreadID
        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: envID, threadID: resolvedWireID)
            ?? (resolvedWireID != rawThreadID ? bridge.activeMarkdownSnapshot(environmentID: envID, threadID: rawThreadID) : nil)
        let inheritedLines = LiveGoatCoreClientProjections.extractInheritedHistoryLines(
            fromSegments: parsedPage.inheritedSegments
        )
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            lines: parsedPage.lines,
            inheritedLines: inheritedLines,
            activeMarkdownOverride: activeMarkdown
        )
        let hydratedMessages = hydrateCachedAttachmentPreviews(
            environmentID: envID,
            messages: projected.messages
        )
        for message in hydratedMessages {
            if let apprID = message.inlineApproval?.decisionID {
                frames.recordThreadRequestTarget(requestID: apprID, environmentID: envID, threadID: rawThreadID)
            }
            if let askID = message.askRequest?.decisionID {
                frames.recordThreadRequestTarget(requestID: askID, environmentID: envID, threadID: rawThreadID)
            }
        }
        if projected.maxSeq > 0 {
            lock.withLock {
                maxSeqByScopedThread[scoped] = max(maxSeqByScopedThread[scoped] ?? 0, projected.maxSeq)
            }
        }

        var outboxRecords = (try? bridge.listOutbox(environmentID: envID, scopeID: resolvedWireID)) ?? []
        if resolvedWireID != rawThreadID {
            let extra = (try? bridge.listOutbox(environmentID: envID, scopeID: rawThreadID)) ?? []
            if !extra.isEmpty {
                var seenIDs = Set(outboxRecords.map(\.entryID))
                for record in extra where seenIDs.insert(record.entryID).inserted {
                    outboxRecords.append(record)
                }
            }
        }
        let outboxEntries = LiveGoatCoreClientProjections.projectOutboxEntries(outboxRecords)
        let summary = try await fetchThreadSummary(environmentID: envID, rawThreadID: rawThreadID, fallbackPinned: nil, fallbackArchived: nil)
        let cardMeta = frames.threadCardMetadata(environmentID: envID, rawThreadID: rawThreadID)
        let availableModels = frames.catalog.liveModelsByEnvironment()[envID]?.models ?? []
        let storedConfig = lock.withLock { composerConfigByScopedThread[scoped] }
        let storedBaseline = frames.catalog.composerConfigBaseline(forScopedThread: scoped)
        let config: ComposerConfiguration
        if let engine = cardMeta?.engine {
            if let storedConfig, storedBaseline == engine {
                config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
            } else {
                if storedConfig != nil || storedBaseline != nil {
                    lock.withLock { _ = composerConfigByScopedThread.removeValue(forKey: scoped) }
                    frames.catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                }
                config = engine.toComposerConfiguration(availableModels: availableModels)
            }
        } else if let storedConfig {
            config = LiveThreadEngineConfig.enrichLabel(for: storedConfig, availableModels: availableModels)
        } else {
            config = ComposerConfiguration()
        }
        let isStreaming: Bool
        if projected.sawRunLifecycle && !projected.hasOpenRun {
            isStreaming = false
        } else {
            let hasLiveStreamingMessage = hydratedMessages.contains(where: \.isStreaming)
            isStreaming = projected.hasOpenRun || summary.runState == .running || hasLiveStreamingMessage
        }
        let workspaceRoot = cardMeta?.workspaceRoot ?? summary.projectWorkspaceRoot
        let rawFeedSource = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: parsedPage.lines,
            inheritedLines: inheritedLines,
            foldedTurns: parsedPage.foldedTurns,
            messages: hydratedMessages,
            isStreamingActive: isStreaming,
            threadID: resolvedWireID
        )
        let feedSource = hydrateCachedAttachmentPreviews(environmentID: envID, feed: rawFeedSource)
        let isSideChat = (cardMeta?.sideChatOfThreadID ?? summary.sideChatOfThreadID) != nil
        let sideChatAllowed = !isOffline && !isSideChat
        return ThreadDetailSnapshot(
            summary: summary,
            messages: hydratedMessages,
            activeModelLabel: config.modelLabel,
            composerConfig: config,
            availableModels: availableModels,
            autocompleteItems: [],
            outboxEntries: outboxEntries,
            isStreamingActive: isStreaming,
            isMachineOffline: isOffline,
            providerSlashCommands: parsedPage.providerSlashCommands,
            sideChatAllowed: sideChatAllowed,
            feed: feedSource,
            workspaceRoot: workspaceRoot,
            hasMoreHistory: parsedPage.hasMore,
            oldestHistorySeq: parsedPage.oldestSeq
        )
    }
}

extension CutoverGatedGoatCoreClient: ThreadHistoryPaginationClient {
    public var supportsThreadHistoryPagination: Bool { true }

    public func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int
    ) async throws -> ThreadHistoryPageResult {
        try await gated("loading earlier thread history") { underlying in
            guard let paginator = underlying as? any ThreadHistoryPaginationClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory")
            }
            return try await paginator.loadOlderThreadHistory(
                threadID: threadID,
                machineID: machineID,
                beforeSeq: beforeSeq,
                limit: limit
            )
        }
    }

    public func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult? {
        try await gated("loading earlier turn work") { underlying in
            guard let paginator = underlying as? any ThreadHistoryPaginationClient else {
                return nil
            }
            return try await paginator.loadDeferredTurnWork(
                threadID: threadID,
                machineID: machineID,
                runID: runID
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadHistoryPaginationClient {
    var supportsThreadHistoryPagination: Bool {
        guard let ready = resolvedClientIfReady() else { return true }
        return (ready as? any ThreadHistoryPaginationClient)?.supportsThreadHistoryPagination ?? false
    }

    func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int
    ) async throws -> ThreadHistoryPageResult {
        guard let paginator = resolveForPenPairing() as? any ThreadHistoryPaginationClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadOlderThreadHistory")
        }
        return try await paginator.loadOlderThreadHistory(
            threadID: threadID,
            machineID: machineID,
            beforeSeq: beforeSeq,
            limit: limit
        )
    }

    func loadDeferredTurnWork(
        threadID: String,
        machineID: String?,
        runID: String
    ) async throws -> ThreadHistoryPageResult? {
        guard let paginator = resolveForPenPairing() as? any ThreadHistoryPaginationClient else {
            return nil
        }
        return try await paginator.loadDeferredTurnWork(
            threadID: threadID,
            machineID: machineID,
            runID: runID
        )
    }
}
