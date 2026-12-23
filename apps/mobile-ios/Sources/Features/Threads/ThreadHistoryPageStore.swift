import Foundation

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

    static let defaultMaxThreads: Int = 6
    static let defaultMaxLinesPerThread: Int = 300
    static let defaultMaxTotalLines: Int = 1_200
    static let defaultMaxFoldedTurnThreads: Int = 12
    static let defaultMaxBaselineSignatures: Int = 64

    private let lock = NSLock()
    private let maxThreads: Int
    private let maxLinesPerThread: Int
    private let maxTotalLines: Int
    private let maxFoldedTurnThreads: Int
    private var entries: [String: Entry] = [:]
    private var order: [String] = []
    private var totalCachedLines: Int = 0
    private var foldedTurnsByScopedThread: [String: [[String: Any]]] = [:]
    private var foldedTurnsOrder: [String] = []
    private var lastSavedBaselineSignature: [String: (seq: UInt64, byteCount: Int)] = [:]
    private var baselineSignatureOrder: [String] = []

    var maxThreadsForTesting: Int { maxThreads }
    var maxLinesPerThreadForTesting: Int { maxLinesPerThread }
    var foldedTurnsThreadCountForTesting: Int { lock.withLock { foldedTurnsByScopedThread.count } }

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
            baselineSignatureOrder.removeAll { $0 == scopedThreadID }
            baselineSignatureOrder.append(scopedThreadID)
            while baselineSignatureOrder.count > Self.defaultMaxBaselineSignatures {
                let evicted = baselineSignatureOrder.removeFirst()
                lastSavedBaselineSignature.removeValue(forKey: evicted)
            }
        }
    }

    init(
        maxThreads: Int = ThreadHistoryPageStore.defaultMaxThreads,
        maxLinesPerThread: Int = ThreadHistoryPageStore.defaultMaxLinesPerThread,
        maxTotalLines: Int = ThreadHistoryPageStore.defaultMaxTotalLines,
        maxFoldedTurnThreads: Int = ThreadHistoryPageStore.defaultMaxFoldedTurnThreads
    ) {
        self.maxThreads = max(1, maxThreads)
        self.maxLinesPerThread = max(1, min(maxLinesPerThread, ThreadHistoryPageMerger.maxCachedLinesPerThread))
        self.maxTotalLines = max(self.maxLinesPerThread, maxTotalLines)
        self.maxFoldedTurnThreads = max(self.maxThreads, maxFoldedTurnThreads)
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
            foldedTurnsOrder.removeAll { $0 == scopedThreadID }
            foldedTurnsOrder.append(scopedThreadID)
            while foldedTurnsOrder.count > maxFoldedTurnThreads {
                let evicted = foldedTurnsOrder.removeFirst()
                foldedTurnsByScopedThread.removeValue(forKey: evicted)
            }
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
            let effectiveOldest: UInt64? = entry.hasOwnMore ? (entry.oldestSeq ?? beforeSeq) : 1
            let decision = ThreadHistoryPageMerger.computePaginationState(
                oldestSeq: min(effectiveOldest ?? 1, beforeSeq),
                inheritedNextCursor: entry.inheritedNextCursor,
                inheritedStatus: entry.inheritedStatus
            )
            if decision.nextAction == "read_inherited_cursor" || decision.nextAction == "read_inherited_pending" {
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
        lock.withLock {
            guard let entry = entries[scopedThreadID] else { return nil }
            order.removeAll { $0 == scopedThreadID }
            order.append(scopedThreadID)
            return entry.asParsedPage
        }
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
            // These lines came before, from another request for them. What is behind them did not change.
            let cameBefore = !ownAdvanced && (existing?.oldestSeq.map { $0 < requestedBeforeSeq } ?? false)
            let hasOwnMore = cameBefore
                ? existing?.hasOwnMore ?? false
                : ownAdvanced && !hitCap && older.hasOwnMore && (newOldest.map { $0 > 1 } ?? false)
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
                foldedTurnsOrder.removeAll { $0 == scopedThreadID }
                foldedTurnsOrder.append(scopedThreadID)
            } else {
                foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
                foldedTurnsOrder.removeAll { $0 == scopedThreadID }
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
            if let removed = entries.removeValue(forKey: scopedThreadID) {
                totalCachedLines = max(0, totalCachedLines - removed.lines.count)
            }
            foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
            foldedTurnsOrder.removeAll { $0 == scopedThreadID }
            lastSavedBaselineSignature.removeValue(forKey: scopedThreadID)
            baselineSignatureOrder.removeAll { $0 == scopedThreadID }
            order.removeAll { $0 == scopedThreadID }
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            entries = entries.filter { !$0.key.hasPrefix(prefix) }
            totalCachedLines = entries.values.reduce(0) { $0 + $1.lines.count }
            foldedTurnsByScopedThread = foldedTurnsByScopedThread.filter { !$0.key.hasPrefix(prefix) }
            foldedTurnsOrder.removeAll { $0.hasPrefix(prefix) }
            lastSavedBaselineSignature = lastSavedBaselineSignature.filter { !$0.key.hasPrefix(prefix) }
            baselineSignatureOrder.removeAll { $0.hasPrefix(prefix) }
            order.removeAll { $0.hasPrefix(prefix) }
        }
    }

    func clearAll() {
        lock.withLock {
            entries.removeAll()
            totalCachedLines = 0
            foldedTurnsByScopedThread.removeAll()
            foldedTurnsOrder.removeAll()
            lastSavedBaselineSignature.removeAll()
            baselineSignatureOrder.removeAll()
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
        if let previous = entries[key] {
            totalCachedLines = max(0, totalCachedLines - previous.lines.count)
        }
        entries[key] = entry
        totalCachedLines += entry.lines.count
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > maxThreads || (order.count > 1 && totalCachedLines > maxTotalLines) {
            let evicted = order.removeFirst()
            if let removed = entries.removeValue(forKey: evicted) {
                totalCachedLines = max(0, totalCachedLines - removed.lines.count)
            }
            foldedTurnsByScopedThread.removeValue(forKey: evicted)
            foldedTurnsOrder.removeAll { $0 == evicted }
            lastSavedBaselineSignature.removeValue(forKey: evicted)
            baselineSignatureOrder.removeAll { $0 == evicted }
        }
    }
}
