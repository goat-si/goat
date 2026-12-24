import Foundation
import Observation

/// W4-1 history search scope (RN `packages/goat2-client/src/appState/historySearch.ts:17`).
public enum HistorySearchScope: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case thread
    case subtree
    case all

    public var id: String { rawValue }

    /// Tab chip title matching RN `HistorySearchSheet.tsx:111-112`, localized EN/KO.
    public func label(thisLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .thread: return FindL10n.localizedThisLabel(thisLabel, locale: locale)
        case .subtree: return FindL10n.scopeSubtree(locale: locale)
        case .all: return FindL10n.scopeAllChats(locale: locale)
        }
    }
}

/// Source kind of a history hit (RN `ThreadSearchHit["source"]`, `HistorySearchSheet.tsx:41`).
public enum HistorySearchHitSource: String, Sendable, Equatable, Hashable {
    case user
    case assistant
    case title

    public var displayLabel: String {
        displayLabel(locale: GoatL10n.activeLocale)
    }

    public func displayLabel(locale: Locale) -> String {
        switch self {
        case .user: return FindL10n.sourceYou(locale: locale)
        case .assistant: return FindL10n.sourceAssistant(locale: locale)
        case .title: return FindL10n.sourceTitle(locale: locale)
        }
    }
}

/// One search match returned by `search_threads` (RN `Goat2HistoryHit`).
public struct HistorySearchHit: Identifiable, Sendable, Equatable, Hashable {
    public let threadId: String
    public let title: String
    public let source: HistorySearchHitSource
    public let snippet: String
    public let messageId: String?
    public let messageCreatedAt: String?
    public let hostName: String?

    public var id: String { "\(threadId):\(messageId ?? "title"):\(snippet.hashValue)" }

    public init(
        threadId: String,
        title: String,
        source: HistorySearchHitSource,
        snippet: String,
        messageId: String? = nil,
        messageCreatedAt: String? = nil,
        hostName: String? = nil
    ) {
        self.threadId = threadId
        self.title = title
        self.source = source
        self.snippet = snippet
        self.messageId = messageId
        self.messageCreatedAt = messageCreatedAt
        self.hostName = hostName
    }
}

/// Result payload of a W4-1 history search (RN `Goat2HistorySearchResult`).
public struct HistorySearchResult: Sendable, Equatable {
    public let hits: [HistorySearchHit]
    public let localOnly: Bool
    public let truncated: Bool
    public let indexComplete: Bool
    public let unavailableHosts: [HistorySearchUnavailableHost]

    public init(
        hits: [HistorySearchHit],
        localOnly: Bool = false,
        truncated: Bool = false,
        indexComplete: Bool = true,
        unavailableHosts: [HistorySearchUnavailableHost] = []
    ) {
        self.hits = hits
        self.localOnly = localOnly
        self.truncated = truncated
        self.indexComplete = indexComplete
        self.unavailableHosts = unavailableHosts
    }

    public static let empty = HistorySearchResult(hits: [])
}

/// One match coordinate returned by host-side `find_in_thread` (`HostFrame::ThreadFindMatches`,
/// `crates/goat2-contracts/src/thread_search.rs:434-467`).
public struct ThreadFindMatchCoord: Identifiable, Sendable, Equatable, Hashable {
    public let entryId: String
    public let runId: String?
    public let occurrence: UInt32
    public let seq: UInt64
    public let sourceThreadId: String?

    public var id: String { "\(sourceThreadId ?? ""):\(entryId)#\(occurrence)@\(seq)" }

    public init(
        entryId: String,
        runId: String? = nil,
        occurrence: UInt32 = 0,
        seq: UInt64 = 0,
        sourceThreadId: String? = nil
    ) {
        self.entryId = entryId
        self.runId = runId
        self.occurrence = occurrence
        self.seq = seq
        self.sourceThreadId = sourceThreadId
    }
}

/// Result payload of host-side single-thread find (`ClientFrame::FindInThread` -> `HostFrame::ThreadFindMatches`).
public struct ThreadFindResult: Sendable, Equatable {
    public let threadId: String
    public let matches: [ThreadFindMatchCoord]
    public let total: Int
    public let truncated: Bool
    public let incomplete: Bool
    public let scannedThroughSeq: UInt64
    public let machineNodeId: String?

    public init(
        threadId: String,
        matches: [ThreadFindMatchCoord],
        total: Int,
        truncated: Bool = false,
        incomplete: Bool = false,
        scannedThroughSeq: UInt64 = 0,
        machineNodeId: String? = nil
    ) {
        self.threadId = threadId
        self.matches = matches
        self.total = total
        self.truncated = truncated
        self.incomplete = incomplete
        self.scannedThroughSeq = scannedThroughSeq
        self.machineNodeId = machineNodeId
    }

    public static func empty(threadId: String) -> ThreadFindResult {
        ThreadFindResult(threadId: threadId, matches: [], total: 0)
    }
}

/// Wire request builder and response parser matching `packages/goat2-client/src/appState/historySearch.ts`
/// and `packages/client-runtime/src/goat2/historySearchMethods.ts`.
public enum HistorySearchWire: Sendable {
    public static let pageSize = 30
    public static let hitsPerThread = 5
    public static let contextMessages = 1
    public static let debounceMilliseconds: UInt64 = 160
    public static let maxQueryLength = 200

    /// Decodes a runtime composite remote thread ID (`goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>`).
    public static func decodeRemoteThreadID(_ value: String) -> (nodeId: String, rawThreadId: String)? {
        let stripped = HostScopedThreadID.rawThreadID(from: value)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard stripped.hasPrefix("goat2-remote:") else { return nil }
        let rest = stripped.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let encodedNode = String(rest[..<colon])
        let rawThread = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        let decodedNode = (encodedNode.removingPercentEncoding ?? encodedNode)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !decodedNode.isEmpty, !rawThread.isEmpty else { return nil }
        return (nodeId: decodedNode, rawThreadId: rawThread)
    }

    /// Builds parameters for `ClientFrame::FindInThread` (`crates/goat2-contracts/src/subscribe/client_frame_threads_git.rs:198-223`).
    public static func findInThreadRequestParams(
        query: String,
        threadId: String,
        machine: [String: Any]? = nil,
        includeInherited: Bool = true
    ) -> [String: Any]? {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let clampedQuery = String(trimmed.prefix(maxQueryLength))
        let resolvedThread: String
        var resolvedMachine = machine
        if let decoded = decodeRemoteThreadID(threadId) {
            resolvedThread = decoded.rawThreadId
            if resolvedMachine == nil {
                resolvedMachine = ["nodeId": decoded.nodeId, "name": decoded.nodeId]
            }
        } else {
            resolvedThread = HostScopedThreadID.rawThreadID(from: threadId)
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !resolvedThread.isEmpty else { return nil }
        var params: [String: Any] = [
            "threadId": resolvedThread,
            "query": clampedQuery,
        ]
        if let resolvedMachine {
            params["machine"] = resolvedMachine
        }
        if includeInherited {
            params["includeInherited"] = true
        }
        return params
    }

    /// Parses a `HostFrame::ThreadFindMatches` RPC JSON response.
    public static func parseFindInThreadResponseJSON(_ rawJSON: String?) throws -> ThreadFindResult {
        guard let rawJSON, let data = rawJSON.data(using: .utf8),
              let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return in-thread find matches")
        }
        let body = (root["threadFindMatches"] as? [String: Any])
            ?? ((root["value"] as? [String: Any])?["threadFindMatches"] as? [String: Any])
            ?? root
        guard let rawMatches = body["matches"] as? [[String: Any]] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return in-thread find matches")
        }
        let threadId = (body["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let machineNodeId = ((body["machine"] as? [String: Any])?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let coords: [ThreadFindMatchCoord] = rawMatches.compactMap { entry in
            guard let entryId = (entry["entryId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !entryId.isEmpty else {
                return nil
            }
            let runId = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let occurrence = UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(entry["occurrence"]) ?? 0)
            let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? 0
            let sourceThreadId = (entry["sourceThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return ThreadFindMatchCoord(
                entryId: entryId,
                runId: (runId?.isEmpty == false) ? runId : nil,
                occurrence: occurrence,
                seq: seq,
                sourceThreadId: (sourceThreadId?.isEmpty == false) ? sourceThreadId : nil
            )
        }
        let total = (body["total"] as? Int)
            ?? LiveGoatCoreClientProjections.uint64Value(body["total"]).map { Int(clamping: $0) }
            ?? coords.count
        let scannedThroughSeq = LiveGoatCoreClientProjections.uint64Value(body["scannedThroughSeq"]) ?? 0
        return ThreadFindResult(
            threadId: threadId,
            matches: coords,
            total: total,
            truncated: (body["truncated"] as? Bool) == true,
            incomplete: (body["incomplete"] as? Bool) == true,
            scannedThroughSeq: scannedThroughSeq,
            machineNodeId: (machineNodeId?.isEmpty == false) ? machineNodeId : nil
        )
    }

    /// Parses an ISO-8601 timestamp string, supporting both fractional-seconds and plain RFC 3339 formats.
    public static func parseISO8601Date(_ iso: String?) -> Date? {
        guard let raw = iso?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: raw) { return date }
        let standard = ISO8601DateFormatter()
        standard.formatOptions = [.withInternetDateTime]
        return standard.date(from: raw)
    }

    /// Returns the `search_threads` parameter dictionary, or `nil` when there is nothing to send:
    /// fewer than 2 trimmed characters, or `thread`/`subtree` without a local thread ID.
    public static func requestParams(
        query: String,
        scope: HistorySearchScope,
        threadId: String?
    ) -> [String: Any]? {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else { return nil }
        if scope == .all {
            return [
                "query": trimmed,
                "scope": "all",
                "limit": pageSize,
            ]
        }
        guard let threadId, !threadId.isEmpty, !ThreadFloatingControlLogic.isRemoteMachineThread(threadId) else {
            return nil
        }
        return [
            "query": trimmed,
            "scope": scope.rawValue,
            "threadId": threadId,
            "hitsPerThread": hitsPerThread,
            "contextMessages": contextMessages,
            "limit": pageSize,
        ]
    }

    /// Parses a `search_threads` RPC JSON response (`searchThreads` envelope or top-level object).
    public static func parseResponseJSON(_ rawJSON: String?) throws -> HistorySearchResult {
        guard let rawJSON, let data = rawJSON.data(using: .utf8),
              let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return search results")
        }
        let body = (root["searchThreads"] as? [String: Any])
            ?? ((root["value"] as? [String: Any])?["searchThreads"] as? [String: Any])
            ?? root
        guard let rawMatches = body["matches"] as? [[String: Any]] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return search results")
        }
        let hits: [HistorySearchHit] = rawMatches.compactMap { entry in
            guard let rawThreadId = (entry["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawThreadId.isEmpty else {
                return nil
            }
            let host = (entry["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let threadId: String
            if let host, !host.isEmpty {
                threadId = "goat2-remote:\(host):\(rawThreadId)"
            } else {
                threadId = rawThreadId
            }
            let title = (entry["title"] as? String) ?? ""
            let sourceRaw = (entry["source"] as? String)?.lowercased() ?? "assistant"
            let source = HistorySearchHitSource(rawValue: sourceRaw) ?? .assistant
            let snippet = (entry["snippet"] as? String) ?? ""
            let rawMsgID = (entry["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let messageId = (rawMsgID?.isEmpty == false) ? rawMsgID : nil
            let messageCreatedAt = entry["messageCreatedAt"] as? String
            let hostName = (entry["hostName"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return HistorySearchHit(
                threadId: threadId,
                title: title,
                source: source,
                snippet: snippet,
                messageId: messageId,
                messageCreatedAt: messageCreatedAt,
                hostName: (hostName?.isEmpty == false) ? hostName : nil
            )
        }
        return HistorySearchResult(
            hits: hits,
            localOnly: (body["localOnly"] as? Bool) == true,
            truncated: (body["truncated"] as? Bool) == true,
            indexComplete: (body["indexComplete"] as? Bool) ?? true,
            unavailableHosts: HistorySearchUnavailableHost.list(from: body)
        )
    }

    /// Formats an ISO-8601 message timestamp for a hit row (`HistorySearchSheet.tsx:28-32`).
    public static func formattedTimestamp(_ iso: String?) -> String? {
        guard let date = parseISO8601Date(iso) else { return nil }
        let display = DateFormatter()
        display.dateStyle = .short
        display.timeStyle = .short
        return display.string(from: date)
    }
}

public enum HistorySearchStatus: Sendable, Equatable {
    case idle
    case searching
    case done
    case failed
}

/// View model for `HistorySearchSheetView` matching RN `HistorySearchSheet.tsx`.
@Observable
@MainActor
public final class HistorySearchViewModel {
    public typealias SearchAction = @Sendable (_ query: String, _ scope: HistorySearchScope) async throws -> HistorySearchResult

    public let threadId: String
    public let thisLabel: String
    public var scope: HistorySearchScope = .thread
    public var query: String
    public private(set) var status: HistorySearchStatus = .idle
    public private(set) var hits: [HistorySearchHit] = []
    public private(set) var localOnly: Bool = false
    public private(set) var unavailableHosts: [HistorySearchUnavailableHost] = []

    private let searchAction: SearchAction
    private let debounceNanoseconds: UInt64
    private var sequence: Int = 0
    private var pendingTask: Task<Void, Never>?

    public init(
        threadId: String,
        thisLabel: String = "This thread",
        initialQuery: String = "",
        debounceNanoseconds: UInt64 = HistorySearchWire.debounceMilliseconds * 1_000_000,
        searchAction: @escaping SearchAction
    ) {
        self.threadId = threadId
        self.thisLabel = thisLabel
        self.query = String(initialQuery.prefix(HistorySearchWire.maxQueryLength))
        self.debounceNanoseconds = debounceNanoseconds
        self.searchAction = searchAction
    }

    /// Shows each hit's thread title on Subtree and All chats (RN `HistorySearchSheet.tsx:115-116`).
    public var showsHitTitle: Bool {
        scope != .thread
    }

    public var trimmedQuery: String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func startIfNeeded() {
        if !query.isEmpty {
            scheduleSearch(query: query, scope: scope)
        }
    }

    public func updateQuery(_ next: String) {
        let clamped = String(next.prefix(HistorySearchWire.maxQueryLength))
        guard clamped != query else { return }
        query = clamped
        scheduleSearch(query: clamped, scope: scope)
    }

    public func selectScope(_ next: HistorySearchScope) {
        guard next != scope else { return }
        scope = next
        scheduleSearch(query: query, scope: next)
    }

    public func retry() {
        scheduleSearch(query: query, scope: scope)
    }

    public func cancel() {
        sequence += 1
        pendingTask?.cancel()
        pendingTask = nil
    }

    private func scheduleSearch(query nextQuery: String, scope nextScope: HistorySearchScope) {
        pendingTask?.cancel()
        pendingTask = nil
        sequence += 1
        let requestSeq = sequence
        let trimmed = nextQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2 else {
            status = .idle
            hits = []
            localOnly = false
            unavailableHosts = []
            return
        }
        status = .searching
        let delay = debounceNanoseconds
        let action = searchAction
        pendingTask = Task { [weak self] in
            if delay > 0 {
                try? await Task.sleep(nanoseconds: delay)
            }
            guard !Task.isCancelled else { return }
            do {
                let result = try await action(nextQuery, nextScope)
                guard !Task.isCancelled, let self, self.sequence == requestSeq else { return }
                self.hits = result.hits
                self.localOnly = result.localOnly
                self.unavailableHosts = result.unavailableHosts
                self.status = .done
            } catch {
                guard !Task.isCancelled, let self, self.sequence == requestSeq else { return }
                self.hits = []
                self.localOnly = false
                self.unavailableHosts = []
                self.status = .failed
            }
        }
    }
}
