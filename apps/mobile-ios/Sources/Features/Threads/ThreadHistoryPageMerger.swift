import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif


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
    /// The page is empty because the machine cannot decode its lines, not because the thread is.
    let isUndecodable: Bool
    /// The log these lines come from. Nil when the machine does not say.
    let epoch: String?
    /// Loaded lines above a hole. The other fields speak of the newest lines without one.
    let behind: ThreadLinesBehind?
    /// A newer answer came first, so this one said nothing about the end of the thread.
    var isOvertaken = false

    init(
        lines: [[String: Any]],
        hasMore: Bool,
        oldestSeq: UInt64?,
        newestSeq: UInt64?,
        foldedTurns: [[String: Any]]?,
        providerSlashCommands: [ComposerProviderSlashCommand] = [],
        inheritedSegments: [[String: Any]] = [],
        inheritedNextCursor: [String: Any]? = nil,
        inheritedStatus: String? = nil,
        isUndecodable: Bool = false,
        epoch: String? = nil,
        behind: ThreadLinesBehind? = nil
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
        self.isUndecodable = isUndecodable
        self.epoch = epoch
        self.behind = behind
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
        /// The host counts lines it cannot decode toward a page but does not send them, so a page can be empty with more before it.
        public let isUndecodable: Bool
        /// The log these lines were read from. A log that was written anew has another one. Nil from older hosts.
        public let epoch: String?

        /// The host cannot read the thread this one was forked from.
        var isParentUnavailable: Bool { inheritedStatus == "incomplete" && inheritedNextCursor == nil && inheritedSegments.isEmpty }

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
            inheritedStatus: String? = nil,
            isUndecodable: Bool = false,
            epoch: String? = nil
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
            self.isUndecodable = isUndecodable
            self.epoch = epoch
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
            inheritedStatus: inheritedStatus,
            isUndecodable: lines.isEmpty && hasMore && inheritedSegments.isEmpty && inheritedNextCursor == nil,
            epoch: ((pageObj["epoch"] as? String) ?? (root["epoch"] as? String)).flatMap { $0.isEmpty ? nil : $0 }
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
        inheritedStatus: String? = nil,
        epoch: String? = nil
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
        if let epoch { payload["epoch"] = epoch }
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

public struct ThreadHistoryPaginationDecision: Sendable, Equatable {
    public let hasMore: Bool
    public let hasMoreLocal: Bool
    public let hasMoreInherited: Bool
    public let nextLocalBeforeSeq: UInt64?
    public let nextInheritedCursorJSON: String?
    public let inheritedStatus: String?
    public let nextAction: String
}

extension ThreadHistoryPageMerger {
    /// Delegates pagination next-action calculation to Rust `LANE-RS-9` `wire_compute_history_pagination_state`
    /// (`crates/goat2-client-ffi/src/mobile_wire_ffi.rs`).
    public static func computePaginationState(
        oldestSeq: UInt64?,
        inheritedNextCursor: [String: Any]?,
        inheritedStatus: String?
    ) -> ThreadHistoryPaginationDecision {
        #if canImport(GoatClientCore)
        let inheritedJSON: String? = {
            guard inheritedNextCursor != nil || inheritedStatus != nil else { return nil }
            var obj: [String: Any] = ["status": inheritedStatus ?? "resolved"]
            if let inheritedNextCursor { obj["nextCursor"] = inheritedNextCursor }
            return LiveGoatCoreClientProjections.encodeJSON(obj)
        }()
        if let state = try? GoatClientCore.wireComputeHistoryPaginationState(
            oldestSeq: oldestSeq,
            inheritedHistoryJson: inheritedJSON
        ) {
            return ThreadHistoryPaginationDecision(
                hasMore: state.hasMore,
                hasMoreLocal: state.hasMoreLocal,
                hasMoreInherited: state.hasMoreInherited,
                nextLocalBeforeSeq: state.nextLocalBeforeSeq,
                nextInheritedCursorJSON: state.nextInheritedCursorJson,
                inheritedStatus: state.inheritedStatus,
                nextAction: state.nextAction
            )
        }
        #endif
        let hasLocal = (oldestSeq ?? 0) > 1
        let hasCursor = inheritedNextCursor != nil
        let normalizedStatus = inheritedStatus?.lowercased()
        let hasInherited = hasCursor || normalizedStatus == "pending"
        let action: String = if hasLocal {
            "read_local_before"
        } else if hasCursor {
            "read_inherited_cursor"
        } else if normalizedStatus == "pending" {
            "read_inherited_pending"
        } else {
            "exhausted"
        }
        let cursorJSON = inheritedNextCursor.map { LiveGoatCoreClientProjections.encodeJSON($0) }
        return ThreadHistoryPaginationDecision(
            hasMore: hasLocal || hasInherited,
            hasMoreLocal: hasLocal,
            hasMoreInherited: hasInherited,
            nextLocalBeforeSeq: hasLocal ? oldestSeq : nil,
            nextInheritedCursorJSON: cursorJSON,
            inheritedStatus: normalizedStatus,
            nextAction: action
        )
    }
}
