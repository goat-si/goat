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

/// Optional scroll-up history pagination capability matching RN `loadEarlierHistory` / `read_page`
/// (`before`, `limit`, `hasMore`), forwarded cleanly through `CutoverGatedGoatCoreClient` and
/// `DeferredLiveGoatCoreClient` like `ThreadHistorySearchClient`.
public protocol ThreadHistoryPaginationClient: Sendable {
    var supportsThreadHistoryPagination: Bool { get }

    func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int
    ) async throws -> ThreadHistoryPageResult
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

/// Pure wire helpers for merging `HostFrame::Page` (`lines`, `hasMore`, `seq`) across scroll-up
/// pagination and live silent refreshes without losing previously loaded older turns.
public enum ThreadHistoryPageMerger {
    public static let defaultPageLimit: Int = 100
    public static let maxCachedLinesPerThread: Int = 2_000

    public struct PageMeta {
        public let lines: [[String: Any]]
        public let hasMore: Bool
        public let oldestSeq: UInt64?
        public let foldedTurns: [[String: Any]]?
    }

    public static func extractPageMeta(from pageJSON: String?) -> PageMeta {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) else {
            return PageMeta(lines: [], hasMore: false, oldestSeq: nil, foldedTurns: nil)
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
        let oldestSeq = lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
        let effectiveHasMore = hasMore && (oldestSeq.map { $0 > 1 } ?? false)
        return PageMeta(lines: lines, hasMore: effectiveHasMore, oldestSeq: oldestSeq, foldedTurns: foldedTurns)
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
        bySeq.reserveCapacity(older.count + newer.count)
        for line in older {
            if let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) {
                bySeq[seq] = line
            } else {
                unsequenced.append(line)
            }
        }
        for line in newer {
            if let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) {
                bySeq[seq] = line
            } else {
                unsequenced.append(line)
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
        foldedTurns: [[String: Any]]? = nil
    ) -> String? {
        var payload: [String: Any] = [
            "type": "page",
            "threadId": threadID,
            "lines": lines,
            "hasMore": hasMore,
        ]
        if let foldedTurns, !foldedTurns.isEmpty {
            payload["foldedTurns"] = foldedTurns
        }
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }
}

/// Bounded thread-safe per-client, per-thread cache holding merged `HostFrame::Page` lines so live
/// `refreshSilently()` updates never wipe out older pages loaded by scrolling up.
final class ThreadHistoryPageStore: @unchecked Sendable {
    static let shared = ThreadHistoryPageStore()

    private struct Entry {
        var lines: [[String: Any]]
        var hasMore: Bool
        var oldestSeq: UInt64?
        var foldedTurns: [[String: Any]]?
    }

    private let lock = NSLock()
    private let maxThreads = 16
    private var entries: [String: Entry] = [:]
    private var order: [String] = []

    private func storageKey(clientID: ObjectIdentifier, scopedThreadID: String) -> String {
        "\(UInt(bitPattern: clientID))::\(scopedThreadID)"
    }

    /// Merges a freshly fetched latest tail page (`loadThreadDetail`) with any previously loaded older
    /// pages for this thread, preserving `oldestSeq` and `hasMore` from the older boundary when present.
    func mergeLatestPage(
        clientID: ObjectIdentifier,
        scopedThreadID: String,
        rawThreadID: String,
        pageJSON: String?
    ) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let incoming = ThreadHistoryPageMerger.extractPageMeta(from: pageJSON)
        guard !incoming.lines.isEmpty else {
            return (pageJSON, incoming.hasMore, incoming.oldestSeq)
        }
        let key = storageKey(clientID: clientID, scopedThreadID: scopedThreadID)
        return lock.withLock {
            let next: Entry
            if let existing = entries[key], !existing.lines.isEmpty {
                let merged = ThreadHistoryPageMerger.mergeLines(older: existing.lines, newer: incoming.lines)
                let oldest = merged.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
                let existingOldest = existing.oldestSeq
                let incomingOldest = incoming.oldestSeq
                // Keep the older boundary's `hasMore` when our cached history reaches earlier than the latest tail.
                let carriesOlderHistory = (existingOldest != nil && incomingOldest != nil && existingOldest! < incomingOldest!)
                let hasMore = (carriesOlderHistory ? existing.hasMore : incoming.hasMore) && (oldest.map { $0 > 1 } ?? false)
                next = Entry(
                    lines: merged,
                    hasMore: hasMore,
                    oldestSeq: oldest,
                    foldedTurns: incoming.foldedTurns ?? existing.foldedTurns
                )
            } else {
                next = Entry(
                    lines: incoming.lines,
                    hasMore: incoming.hasMore,
                    oldestSeq: incoming.oldestSeq,
                    foldedTurns: incoming.foldedTurns
                )
            }
            storeLocked(key, entry: next)
            let encoded = ThreadHistoryPageMerger.encodeMergedPageJSON(
                lines: next.lines,
                hasMore: next.hasMore,
                threadID: rawThreadID,
                foldedTurns: next.foldedTurns
            ) ?? pageJSON
            return (encoded, next.hasMore, next.oldestSeq)
        }
    }

    /// Prepends an older page fetched via `read_page(before: beforeSeq, limit:)`, guarding against
    /// non-advancing responses so scroll-up pagination never loops infinitely.
    func prependOlderPage(
        clientID: ObjectIdentifier,
        scopedThreadID: String,
        rawThreadID: String,
        requestedBeforeSeq: UInt64,
        olderPageJSON: String?
    ) -> (mergedPageJSON: String?, loadedLineCount: Int, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        let older = ThreadHistoryPageMerger.extractPageMeta(from: olderPageJSON)
        let key = storageKey(clientID: clientID, scopedThreadID: scopedThreadID)
        return lock.withLock {
            let existing = entries[key]
            let existingLines = existing?.lines ?? []
            let merged = ThreadHistoryPageMerger.mergeLines(older: older.lines, newer: existingLines)
            let newOldest = merged.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
            let advanced = older.oldestSeq.map { $0 < requestedBeforeSeq } ?? false
            let hasMore = advanced && older.hasMore && (newOldest.map { $0 > 1 } ?? false)
            let next = Entry(
                lines: merged,
                hasMore: hasMore,
                oldestSeq: newOldest,
                foldedTurns: existing?.foldedTurns ?? older.foldedTurns
            )
            storeLocked(key, entry: next)
            let encoded = ThreadHistoryPageMerger.encodeMergedPageJSON(
                lines: next.lines,
                hasMore: next.hasMore,
                threadID: rawThreadID,
                foldedTurns: next.foldedTurns
            )
            return (encoded, older.lines.count, next.hasMore, next.oldestSeq)
        }
    }

    func reset(clientID: ObjectIdentifier, scopedThreadID: String? = nil) {
        lock.withLock {
            if let scopedThreadID {
                let key = storageKey(clientID: clientID, scopedThreadID: scopedThreadID)
                entries.removeValue(forKey: key)
                order.removeAll { $0 == key }
            } else {
                let prefix = "\(UInt(bitPattern: clientID))::"
                entries = entries.filter { !$0.key.hasPrefix(prefix) }
                order.removeAll { $0.hasPrefix(prefix) }
            }
        }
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

    func mergeLatestPageWithHistoryCache(
        scoped: String,
        rawThreadID: String,
        pageJSON: String?
    ) -> (mergedPageJSON: String?, hasMoreHistory: Bool, oldestSeq: UInt64?) {
        ThreadHistoryPageStore.shared.mergeLatestPage(
            clientID: ObjectIdentifier(self),
            scopedThreadID: scoped,
            rawThreadID: rawThreadID,
            pageJSON: pageJSON
        )
    }

    public func loadOlderThreadHistory(
        threadID: String,
        machineID: String?,
        beforeSeq: UInt64,
        limit: Int = ThreadHistoryPageMerger.defaultPageLimit
    ) async throws -> ThreadHistoryPageResult {
        let envID = try resolveEnvironmentID(explicit: machineID ?? HostScopedThreadID.environmentID(from: threadID))
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        let isOffline = lock.withLock { socketIDByEnv[envID] == nil }
        if isOffline {
            throw GoatCoreError.environmentOffline(environmentID: envID)
        }
        let cappedLimit = max(1, min(limit, 500))
        let params = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": rawThreadID,
            "before": beforeSeq,
            "limit": cappedLimit,
        ])
        let olderPageJSON = try await performCanonicalRPC(
            environmentID: envID,
            method: "read_page",
            paramsJSON: params
        )
        let merged = ThreadHistoryPageStore.shared.prependOlderPage(
            clientID: ObjectIdentifier(self),
            scopedThreadID: scoped,
            rawThreadID: rawThreadID,
            requestedBeforeSeq: beforeSeq,
            olderPageJSON: olderPageJSON
        )
        let detail = try await buildThreadDetailSnapshot(
            environmentID: envID,
            rawThreadID: rawThreadID,
            scoped: scoped,
            isOffline: false,
            mergedPageJSON: merged.mergedPageJSON,
            hasMoreHistory: merged.hasMoreHistory,
            oldestHistorySeq: merged.oldestSeq
        )
        return ThreadHistoryPageResult(
            detail: detail,
            loadedLineCount: merged.loadedLineCount,
            hasMoreHistory: merged.hasMoreHistory,
            oldestHistorySeq: merged.oldestSeq
        )
    }

    func buildThreadDetailSnapshot(
        environmentID envID: String,
        rawThreadID: String,
        scoped: String,
        isOffline: Bool,
        mergedPageJSON: String?,
        hasMoreHistory: Bool,
        oldestHistorySeq: UInt64?
    ) async throws -> ThreadDetailSnapshot {
        let activeMarkdown = bridge.activeMarkdownSnapshot(environmentID: envID, threadID: rawThreadID)
        let projected = LiveGoatCoreClientProjections.projectThreadPage(
            json: mergedPageJSON,
            activeMarkdownOverride: activeMarkdown
        )
        for message in projected.messages {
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

        let outboxRecords = (try? bridge.listOutbox(environmentID: envID, scopeID: rawThreadID)) ?? []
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
            isStreaming = projected.hasOpenRun || summary.runState == .running || activeMarkdown != nil
        }
        let workspaceRoot = cardMeta?.workspaceRoot ?? summary.projectWorkspaceRoot
        let feedSource = LiveGoatCoreClientFeedProjection.projectFeedSource(
            json: mergedPageJSON,
            messages: projected.messages,
            isStreamingActive: isStreaming
        )
        return ThreadDetailSnapshot(
            summary: summary,
            messages: projected.messages,
            activeModelLabel: config.modelLabel,
            composerConfig: config,
            availableModels: availableModels,
            autocompleteItems: [],
            outboxEntries: outboxEntries,
            isStreamingActive: isStreaming,
            isMachineOffline: isOffline,
            feed: feedSource,
            workspaceRoot: workspaceRoot,
            hasMoreHistory: hasMoreHistory,
            oldestHistorySeq: oldestHistorySeq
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
}
