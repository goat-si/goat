import Foundation
import Observation

/// W4-1 history search scope (RN `packages/goat2-client/src/appState/historySearch.ts:17`).
public enum HistorySearchScope: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case thread
    case subtree
    case all

    public var id: String { rawValue }

    /// Tab chip title matching RN `HistorySearchSheet.tsx:111-112`.
    public func label(thisLabel: String) -> String {
        switch self {
        case .thread: return thisLabel
        case .subtree: return "Subtree"
        case .all: return "All chats"
        }
    }
}

/// Source kind of a history hit (RN `ThreadSearchHit["source"]`, `HistorySearchSheet.tsx:41`).
public enum HistorySearchHitSource: String, Sendable, Equatable, Hashable {
    case user
    case assistant
    case title

    public var displayLabel: String {
        switch self {
        case .user: return "You"
        case .assistant: return "Assistant"
        case .title: return "Title"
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

    public init(
        hits: [HistorySearchHit],
        localOnly: Bool = false,
        truncated: Bool = false,
        indexComplete: Bool = true
    ) {
        self.hits = hits
        self.localOnly = localOnly
        self.truncated = truncated
        self.indexComplete = indexComplete
    }

    public static let empty = HistorySearchResult(hits: [])
}

/// Wire request builder and response parser matching `packages/goat2-client/src/appState/historySearch.ts`
/// and `packages/client-runtime/src/goat2/historySearchMethods.ts`.
public enum HistorySearchWire: Sendable {
    public static let pageSize = 30
    public static let hitsPerThread = 5
    public static let contextMessages = 1
    public static let debounceMilliseconds: UInt64 = 160
    public static let maxQueryLength = 200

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
            indexComplete: (body["indexComplete"] as? Bool) ?? true
        )
    }

    /// Formats an ISO-8601 message timestamp for a hit row (`HistorySearchSheet.tsx:28-32`).
    public static func formattedTimestamp(_ iso: String?) -> String? {
        guard let iso, !iso.isEmpty else { return nil }
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let standard = ISO8601DateFormatter()
        standard.formatOptions = [.withInternetDateTime]
        guard let date = fractional.date(from: iso) ?? standard.date(from: iso) else { return nil }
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
                self.status = .done
            } catch {
                guard !Task.isCancelled, let self, self.sequence == requestSeq else { return }
                self.hits = []
                self.localOnly = false
                self.status = .failed
            }
        }
    }
}
