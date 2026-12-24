import Foundation

/// Bounded thread-safe per-client instance cache holding merged `HostFrame::Page` lines so live
/// `refreshSilently()` updates never wipe out older pages loaded by scrolling up.
/// Owned per `LiveGoatCoreClient` instance (reclaimed automatically on `deinit`, zero global leaks).
///
/// A thread nobody scrolled up keeps its newest `maxLinesPerThread` lines. What leaves that window is still on the machine, so
/// it stays reachable. A thread its reader paged back keeps every line, because dropping the older ones again would end the
/// history at the limit.
final class ThreadHistoryPageStore: @unchecked Sendable {
    /// Lines without a hole between them, and what the machine has before them.
    private struct Stretch {
        var lines: [[String: Any]] = []
        var hasOwnMore = false
        /// Where the next older page starts. Lines of another place (an opened turn far above) never move it.
        var oldestSeq: UInt64?
        var newestSeq: UInt64?
        var inheritedSegments: [[String: Any]] = []
        var inheritedNextCursor: [String: Any]?
        var inheritedStatus: String?

        var hasInheritedMore: Bool { inheritedNextCursor != nil || inheritedStatus == "pending" }
        var hasInheritedState: Bool { !inheritedSegments.isEmpty || inheritedNextCursor != nil || inheritedStatus != nil }

        func touches(_ seq: UInt64) -> Bool {
            guard let oldestSeq, let newestSeq else { return false }
            return oldestSeq <= seq && seq <= newestSeq + 1
        }

        /// Takes the lines of a stretch before this one when no line is missing between them.
        mutating func join(_ next: Stretch) -> Bool {
            guard let oldest = oldestSeq, let newest = next.newestSeq, oldest <= newest + 1 else { return false }
            lines = ThreadHistoryPageMerger.mergeLines(older: next.lines, newer: lines, maxLines: .max)
            if let nextOldest = next.oldestSeq, nextOldest < oldest {
                oldestSeq = nextOldest
                hasOwnMore = next.hasOwnMore
            }
            if next.hasInheritedState {
                inheritedSegments = next.inheritedSegments
                inheritedNextCursor = next.inheritedNextCursor
                inheritedStatus = next.inheritedStatus
            }
            return true
        }
    }

    private struct Entry {
        var window = Stretch()
        /// What the reader had loaded before a refresh landed too far ahead to touch it, nearest first. Joined again once the
        /// pages between have arrived.
        var behind: [Stretch] = []
        /// The reader paged back, or opened the work of a folded turn.
        var isExtended = false
        /// Only what this device saved, maybe long ago. No machine has sent a page since.
        var isSaved = false
        /// The log these lines come from, and the ones it replaced.
        var epoch: String?
        var pastEpochs: Set<String> = []
        var foldedTurns: [[String: Any]]?
        var providerSlashCommands: [ComposerProviderSlashCommand] = []

        var asParsedPage: ThreadParsedPage {
            ThreadParsedPage(
                lines: window.lines,
                hasMore: window.hasOwnMore || window.hasInheritedMore,
                oldestSeq: window.oldestSeq,
                newestSeq: window.newestSeq,
                foldedTurns: foldedTurns,
                providerSlashCommands: providerSlashCommands,
                inheritedSegments: window.inheritedSegments,
                inheritedNextCursor: window.inheritedNextCursor,
                inheritedStatus: window.inheritedStatus,
                epoch: epoch,
                behind: behind.last.map { deepest in
                    ThreadLinesBehind(
                        stretches: behind.reversed().map(\.lines), oldestSeq: deepest.oldestSeq,
                        hasMore: deepest.hasOwnMore || deepest.hasInheritedMore, inheritedSegments: deepest.inheritedSegments
                    )
                }
            )
        }

        /// Puts the stretches back that the window reaches now, and joins those that reach each other.
        mutating func joinStretchesBehind() {
            var index = 0
            while index + 1 < behind.count {
                if behind[index].join(behind[index + 1]) { behind.remove(at: index + 1) } else { index += 1 }
            }
            while let next = behind.first, window.join(next) { behind.removeFirst() }
        }

        mutating func trim(to maxLines: Int) {
            guard !isExtended, window.lines.count > maxLines else { return }
            // What is above a hole is further back than the lines that go.
            behind = []
            window.lines = Array(window.lines.suffix(maxLines))
            if let oldest = ThreadHistoryPageStore.seqBounds(of: window.lines).oldest { window.oldestSeq = max(oldest, window.oldestSeq ?? oldest) }
            window.hasOwnMore = true
            // The parent's messages stand right before the first own line. With that line gone they are read again later.
            guard !window.inheritedSegments.isEmpty || window.inheritedNextCursor != nil else { return }
            window.inheritedSegments = []
            window.inheritedNextCursor = nil
            window.inheritedStatus = "pending"
        }
    }

    /// What an older page brought.
    enum OlderPageOutcome: Equatable {
        case merged
        /// The machine has more, but cannot decode any line of this page.
        case undecodable
        /// The same position again, with nothing new.
        case didNotAdvance
        /// The machine cannot read the thread this one was forked from.
        case parentUnavailable
    }

    static let defaultMaxThreads: Int = 6
    static let defaultMaxLinesPerThread: Int = 300
    static let defaultMaxTotalLines: Int = 1_200
    static let defaultMaxFoldedTurnThreads: Int = 12
    static let defaultMaxBaselineSignatures: Int = 64
    /// Threads read far back that keep their lines, so going to a linked thread and back keeps the place.
    static let maxExtendedThreads: Int = 3
    private static let maxStretchesBehind = 8

    private let lock = NSLock()
    private let maxThreads: Int
    private let maxLinesPerThread: Int
    private let maxTotalLines: Int
    private let maxFoldedTurnThreads: Int
    private var entries: [String: Entry] = [:]
    private var order: [String] = []
    private var foldedTurnsByScopedThread: [String: [[String: Any]]] = [:]
    private var foldedTurnsOrder: [String] = []
    private var lastSavedBaselineSignature: [String: (seq: UInt64, byteCount: Int)] = [:]
    private var baselineSignatureOrder: [String] = []
    /// The threads that open screens show, also covered ones, and whether the reader of the screen is away from the end.
    private var holds: [UUID: (scopedThreadID: String, readerIsAway: Bool)] = [:]

    /// The thread the reader looks at. Its lines are never dropped to make room. Set once, before the first page.
    var threadOnScreen: @Sendable () -> String? = { nil }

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
            let effectiveOldest: UInt64? = entry.window.hasOwnMore ? (entry.window.oldestSeq ?? beforeSeq) : 1
            let decision = ThreadHistoryPageMerger.computePaginationState(
                oldestSeq: min(effectiveOldest ?? 1, beforeSeq),
                inheritedNextCursor: entry.window.inheritedNextCursor,
                inheritedStatus: entry.window.inheritedStatus
            )
            if decision.nextAction == "read_inherited_cursor" || decision.nextAction == "read_inherited_pending" {
                return (true, entry.window.inheritedNextCursor)
            }
            return (beforeSeq <= 1, beforeSeq <= 1 ? entry.window.inheritedNextCursor : nil)
        }
    }

    // MARK: - The reader's place

    /// A screen shows this thread until the token is released. It never makes room for another one, and nothing trims it while the reader of
    /// the screen is away from the end.
    func hold(_ scopedThreadID: String, token: UUID, readerIsAway: Bool) { lock.withLock { holds[token] = (scopedThreadID, readerIsAway) } }
    func release(token: UUID) { lock.withLock { _ = holds.removeValue(forKey: token) } }

    private func isShownLocked(_ scopedThreadID: String, onScreen: String?) -> Bool {
        scopedThreadID == onScreen || holds.values.contains { $0.scopedThreadID == scopedThreadID }
    }

    private func isReadLocked(_ scopedThreadID: String) -> Bool {
        holds.values.contains { $0.scopedThreadID == scopedThreadID && $0.readerIsAway }
    }

    /// The reader asked for older lines: from now on nothing trims this thread. Called before the request leaves, because a live
    /// refresh meanwhile would otherwise move the window away from the page.
    func beginReadingBack(scopedThreadID: String) {
        lock.withLock { entries[scopedThreadID]?.isExtended = true }
    }

    /// Where the next older page starts, and whether the machine has one. Nil when the thread is not held.
    func readingPosition(scopedThreadID: String) -> (oldestSeq: UInt64?, hasOwnMore: Bool)? {
        lock.withLock { entries[scopedThreadID].map { ($0.window.oldestSeq, $0.window.hasOwnMore) } }
    }

    /// A refresh landed too far ahead of what the reader had loaded. The lines between are missing.
    func hasGap(scopedThreadID: String) -> Bool {
        lock.withLock { entries[scopedThreadID]?.behind.isEmpty == false }
    }

    // MARK: - Pages

    /// Merges a freshly fetched latest tail page (`loadThreadDetail`) with any previously loaded older
    /// pages for this thread and returns pre-parsed, seq-sorted lines (ZERO JSON re-encoding).
    /// `isReadingBack` is true for a page that rebuilds what the reader had loaded.
    func mergeLatestPageParsed(
        scopedThreadID: String,
        pageJSON: String?,
        isReadingBack: Bool = false,
        isSaved: Bool = false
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
                inheritedStatus: incoming.inheritedStatus,
                isUndecodable: incoming.isUndecodable
            )
        }
        let onScreen = threadOnScreen()
        return lock.withLock {
            let caughtUpFolded = foldedTurnsByScopedThread[scopedThreadID]
            let page = Stretch(
                lines: LiveGoatCoreClientProjections.sortedEntriesBySeqAscending(incoming.lines), hasOwnMore: incoming.hasOwnMore,
                oldestSeq: incoming.oldestSeq, newestSeq: incoming.newestSeq, inheritedSegments: incoming.inheritedSegments,
                inheritedNextCursor: incoming.inheritedNextCursor,
                // A parent that cannot be read now is not the beginning. Scrolling up asks again and says so.
                inheritedStatus: incoming.isParentUnavailable ? "pending" : incoming.inheritedStatus
            )
            let held = entries[scopedThreadID], isShown = isShownLocked(scopedThreadID, onScreen: onScreen)
            let isRead = isReadLocked(scopedThreadID)
            // The answer to a request from before the log was written anew.
            if let held, let epoch = incoming.epoch, held.pastEpochs.contains(epoch) { return held.asParsedPage.overtaken }
            let isOtherLog = held.map { Self.isOtherLog(page, epoch: incoming.epoch, than: $0) } ?? false
            var next: Entry, isOvertaken = false
            if let existing = held, !isOtherLog, !existing.window.lines.isEmpty, Self.canContinuouslyMerge(existing: existing.window, incoming: page) {
                next = existing
                Self.merge(latest: page, into: &next.window)
                next.foldedTurns = incoming.foldedTurns ?? existing.foldedTurns ?? caughtUpFolded
                if !incoming.providerSlashCommands.isEmpty { next.providerSlashCommands = incoming.providerSlashCommands }
                next.joinStretchesBehind()
            } else if let existing = held, !isOtherLog, Self.isLate(page, epoch: incoming.epoch, for: existing) {
                // A newer answer overtook this one. The log did not get shorter.
                next = existing
                isOvertaken = true
                if let oldest = existing.window.oldestSeq, let newest = page.newestSeq, newest + 1 >= oldest { Self.merge(latest: page, into: &next.window) }
            } else {
                next = Entry(window: page, foldedTurns: incoming.foldedTurns ?? caughtUpFolded, providerSlashCommands: incoming.providerSlashCommands)
                // Without a rewind the lines on screen are still right. They stay above a hole until the pages between have arrived.
                // A saved page that nobody reads gives way: a day of work can lie between it and the new one.
                if let existing = held, !isOtherLog, existing.isExtended || isRead || (isShown && !existing.isSaved),
                   let newest = existing.window.newestSeq, let oldest = page.oldestSeq, oldest > newest {
                    next.behind = [existing.window] + existing.behind
                    // The last one is what the reader went back to. One in the middle is read again when the hole closes.
                    while next.behind.count > Self.maxStretchesBehind { next.behind.remove(at: 1) }
                    next.isExtended = existing.isExtended
                    next.foldedTurns = incoming.foldedTurns ?? existing.foldedTurns ?? caughtUpFolded
                    if next.providerSlashCommands.isEmpty { next.providerSlashCommands = existing.providerSlashCommands }
                }
            }
            next.epoch = incoming.epoch ?? (isOtherLog ? nil : held?.epoch)
            next.pastEpochs = held?.pastEpochs ?? []
            if isOtherLog, let old = held?.epoch { next.pastEpochs.insert(old) }
            if isReadingBack { next.isExtended = true }
            next.isSaved = isSaved
            // A thread that is followed on a screen keeps more, so that its first messages do not go after a few minutes.
            if !isRead { next.trim(to: isShown ? max(maxLinesPerThread, ThreadHistoryPageMerger.maxCachedLinesPerThread) : maxLinesPerThread) }
            storeLocked(scopedThreadID, entry: next, onScreen: onScreen)
            return isOvertaken ? next.asParsedPage.overtaken : next.asParsedPage
        }
    }

    private static func merge(latest page: Stretch, into window: inout Stretch) {
        window.lines = ThreadHistoryPageMerger.mergeLines(older: window.lines, newer: page.lines, maxLines: .max)
        if let held = window.oldestSeq, let oldest = page.oldestSeq, held < oldest {
            // The window reaches further back and knows what is before it.
        } else {
            window.oldestSeq = page.oldestSeq ?? window.oldestSeq
            window.hasOwnMore = page.hasOwnMore
        }
        window.newestSeq = [window.newestSeq, page.newestSeq].compactMap { $0 }.max()
        if window.inheritedSegments.isEmpty {
            window.inheritedNextCursor = page.inheritedNextCursor ?? window.inheritedNextCursor
            window.inheritedStatus = page.inheritedStatus ?? window.inheritedStatus
        }
        window.inheritedSegments = ThreadHistoryPageMerger.mergeInheritedSegments(older: window.inheritedSegments, newer: page.inheritedSegments)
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
            inheritedStatus: page.inheritedStatus,
            epoch: page.epoch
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
    ) -> (page: ThreadParsedPage, loadedLineCount: Int, outcome: OlderPageOutcome) {
        let older = ThreadHistoryPageMerger.extractPageMeta(from: olderPageJSON)
        let onScreen = threadOnScreen()
        return lock.withLock {
            var entry = entries[scopedThreadID] ?? Entry()
            if older.isUndecodable { return (entry.asParsedPage, 0, .undecodable) }
            // From another log than the one held. The next refresh brings its newest page.
            if let old = entry.epoch, let new = older.epoch, old != new { return (entry.asParsedPage, 0, .merged) }
            let held = entry.window
            entry.foldedTurns = entry.foldedTurns ?? older.foldedTurns ?? foldedTurnsByScopedThread[scopedThreadID]
            if entry.providerSlashCommands.isEmpty { entry.providerSlashCommands = older.providerSlashCommands }

            if let oldest = held.oldestSeq, requestedBeforeSeq < oldest {
                // Asked from another place than the window's start: a stretch behind it, or lines on their own.
                if let index = entry.behind.firstIndex(where: { $0.touches(requestedBeforeSeq) }) {
                    Self.extend(&entry.behind[index], with: older, requestedBefore: requestedBeforeSeq)
                } else {
                    entry.window.lines = ThreadHistoryPageMerger.mergeLines(older: older.lines, newer: held.lines, maxLines: .max)
                }
            } else {
                Self.extend(&entry.window, with: older, requestedBefore: requestedBeforeSeq)
            }
            let outcome = Self.mergeInherited(older, into: &entry.window, wasAsked: includedInherited)
            let advanced = entry.window.oldestSeq != held.oldestSeq
            entry.joinStretchesBehind()
            storeLocked(scopedThreadID, entry: entry, onScreen: onScreen)
            let inherited = ThreadHistoryPageMerger.countSegmentLines(entry.window.inheritedSegments)
                - ThreadHistoryPageMerger.countSegmentLines(held.inheritedSegments)
            let own = entry.window.lines.count - held.lines.count
            // A page of lines that an opened turn already brought still moves the reader on.
            let loaded = max(advanced ? 1 : 0, max(0, own) + max(0, inherited))
            return (entry.asParsedPage, loaded, advanced || own > 0 || inherited > 0 ? .merged : outcome)
        }
    }

    private static func extend(_ stretch: inout Stretch, with older: ThreadHistoryPageMerger.PageMeta, requestedBefore: UInt64) {
        stretch.lines = ThreadHistoryPageMerger.mergeLines(older: older.lines, newer: stretch.lines, maxLines: .max)
        stretch.newestSeq = [stretch.newestSeq, older.newestSeq].compactMap { $0 }.max()
        if let oldest = older.oldestSeq, oldest < min(stretch.oldestSeq ?? requestedBefore, requestedBefore) {
            stretch.oldestSeq = oldest
            stretch.hasOwnMore = older.hasOwnMore
        } else if let oldest = stretch.oldestSeq, oldest < requestedBefore {
            // These lines came before, from another request for them. What is behind them did not change.
        } else {
            stretch.oldestSeq = stretch.oldestSeq ?? older.oldestSeq
            stretch.hasOwnMore = false
        }
    }

    /// While a fork's own lines are read the host leaves out `inheritedHistory`, so what is known about its parent stays.
    private static func mergeInherited(
        _ older: ThreadHistoryPageMerger.PageMeta, into window: inout Stretch, wasAsked: Bool
    ) -> OlderPageOutcome {
        let isSilent = older.inheritedStatus == nil && older.inheritedNextCursor == nil && older.inheritedSegments.isEmpty
        if !wasAsked, isSilent { return .merged }
        if older.isParentUnavailable {
            // Not the beginning. The position stays, so a retry asks from here.
            if window.inheritedNextCursor == nil { window.inheritedStatus = "pending" }
            return .parentUnavailable
        }
        let asked = window.inheritedNextCursor
        window.inheritedSegments = ThreadHistoryPageMerger.mergeInheritedSegments(older: older.inheritedSegments, newer: window.inheritedSegments)
        window.inheritedNextCursor = older.inheritedNextCursor
        if let status = older.inheritedStatus {
            window.inheritedStatus = status
        } else if older.inheritedNextCursor != nil {
            window.inheritedStatus = "pending"
        } else if !window.inheritedSegments.isEmpty {
            window.inheritedStatus = "resolved"
        }
        guard wasAsked, window.hasInheritedMore else { return .merged }
        let isSamePlace = (asked as NSDictionary?) == (older.inheritedNextCursor as NSDictionary?)
        return isSamePlace ? .didNotAdvance : .merged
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
        let onScreen = threadOnScreen()
        return lock.withLock {
            var entry = entries[scopedThreadID] ?? Entry()
            let remainingFolded = (entry.foldedTurns ?? foldedTurnsByScopedThread[scopedThreadID])?.filter {
                ($0["runId"] as? String)?.feedTrimmedNonEmpty != runID
            }
            foldedTurnsOrder.removeAll { $0 == scopedThreadID }
            if let remainingFolded, !remainingFolded.isEmpty {
                foldedTurnsByScopedThread[scopedThreadID] = remainingFolded
                foldedTurnsOrder.append(scopedThreadID)
            } else {
                foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
            }
            entry.foldedTurns = remainingFolded?.isEmpty == true ? nil : remainingFolded
            if !fetched.providerSlashCommands.isEmpty { entry.providerSlashCommands = fetched.providerSlashCommands }
            // The work was opened to be read, so nothing trims it again.
            entry.isExtended = true
            if let newest = fetched.newestSeq, let oldest = entry.window.oldestSeq, newest + 1 < oldest {
                entry.window.lines = ThreadHistoryPageMerger.mergeLines(older: fetched.lines, newer: entry.window.lines, maxLines: .max)
            } else if let newest = fetched.newestSeq {
                Self.extend(&entry.window, with: fetched, requestedBefore: newest + 1)
            }
            entry.joinStretchesBehind()
            storeLocked(scopedThreadID, entry: entry, onScreen: onScreen)
            return (entry.asParsedPage, fetched.lines.count)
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

    // MARK: - Making room

    private func forgetLocked(_ scopedThreadID: String) {
        entries.removeValue(forKey: scopedThreadID)
        order.removeAll { $0 == scopedThreadID }
        foldedTurnsByScopedThread.removeValue(forKey: scopedThreadID)
        foldedTurnsOrder.removeAll { $0 == scopedThreadID }
        lastSavedBaselineSignature.removeValue(forKey: scopedThreadID)
        baselineSignatureOrder.removeAll { $0 == scopedThreadID }
    }

    func clearThread(_ scopedThreadID: String) {
        lock.withLock { forgetLocked(scopedThreadID) }
    }

    func clearEnvironment(_ environmentID: String) {
        let prefix = "\(environmentID)::"
        lock.withLock {
            let known = Set(entries.keys).union(foldedTurnsByScopedThread.keys).union(lastSavedBaselineSignature.keys)
            for key in known where key.hasPrefix(prefix) { forgetLocked(key) }
        }
    }

    /// Drops everything except the threads that open screens show: their readers would lose the place.
    func clearAll() {
        let onScreen = threadOnScreen()
        lock.withLock {
            let known = Set(entries.keys).union(foldedTurnsByScopedThread.keys).union(lastSavedBaselineSignature.keys)
            for key in known where !isShownLocked(key, onScreen: onScreen) { forgetLocked(key) }
        }
    }

    private static func canContinuouslyMerge(existing: Stretch, incoming: Stretch) -> Bool {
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

    /// Whether the newest line both have is the same one. Nil when they have none in common. The machine can leave parts of a line out, so
    /// only what names it counts.
    private static func sharesLine(_ page: Stretch, _ window: Stretch) -> Bool? {
        func number(_ line: [String: Any]) -> UInt64? { LiveGoatCoreClientProjections.uint64Value(line["seq"]) }
        guard let newest = window.newestSeq else { return nil }
        for line in page.lines.reversed() {
            guard let seq = number(line), seq <= newest, let old = window.lines.last(where: { number($0) == seq }) else { continue }
            func name(_ line: [String: Any]) -> [String?] {
                ["type", "at", "runId", "inputId", "requestId"].map { line[$0] as? String } + [(line["item"] as? [String: Any])?["id"] as? String]
            }
            return name(line) == name(old)
        }
        return nil
    }

    /// The log was written anew, so nothing held is part of it. Its epoch says so. Without one a line of the same number that is another one does.
    private static func isOtherLog(_ page: Stretch, epoch: String?, than entry: Entry) -> Bool {
        if let old = entry.epoch, let epoch { return old != epoch }
        return sharesLine(page, entry.window) == false
    }

    /// Whether a page that ends before the held lines shows the same log at an earlier moment. A log that starts again ends before them too.
    private static func isLate(_ page: Stretch, epoch: String?, for entry: Entry) -> Bool {
        guard let held = entry.window.newestSeq, let newest = page.newestSeq, newest < held else { return false }
        return (epoch != nil && entry.epoch == epoch) || sharesLine(page, entry.window) == true
    }

    private func storeLocked(_ key: String, entry: Entry, onScreen: String?) {
        entries[key] = entry
        order.removeAll { $0 == key }
        order.append(key)
        // Threads read far back have their own limit. Counted with the others, one long thread would push out all of them.
        func evictOldest(extended: Bool, while isOver: ([String]) -> Bool) {
            var held = order.filter { entries[$0]?.isExtended == extended }
            while isOver(held), let index = held.firstIndex(where: { $0 != key && !isShownLocked($0, onScreen: onScreen) }) {
                forgetLocked(held.remove(at: index))
            }
        }
        evictOldest(extended: false) { held in
            held.count > maxThreads || held.reduce(0) { $0 + (entries[$1]?.window.lines.count ?? 0) } > maxTotalLines
        }
        evictOldest(extended: true) { $0.count > Self.maxExtendedThreads }
    }
}
