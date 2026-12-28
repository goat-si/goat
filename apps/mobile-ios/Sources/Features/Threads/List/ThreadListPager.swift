import Foundation
import Observation

/// The host query behind the Threads list (RN `useRustShellThreadListQuery`, `useRustShellQueries.ts:315-470`).
/// Native has no on-device card index, so the page comes from `GoatCoreClientProtocol.searchThreads`; a client
/// that cannot answer leaves the list empty with "Load failed · Retry" (fail closed, no fallback list).
@MainActor
@Observable
public final class ThreadListPager {
    public struct Scope: Hashable, Sendable {
        public var machineID: String?
        public var query: String
        /// The project filter. The host query has no project scope, so it is not sent; it only keys the budget, as RN's
        /// scope includes the project refs (`useRustShellQueries.ts:338-359`).
        public var projectKey: String?

        public init(machineID: String?, query: String, projectKey: String? = nil) {
            self.machineID = machineID
            self.query = query
            self.projectKey = projectKey
        }
    }

    public typealias Fetch = @MainActor (ThreadSearchQuery) async throws -> ThreadPageResult

    /// RN `RUST_SHELL_DEFAULT_PAGE_LIMIT`: host rows each Show more adds.
    public static let pageStep = 50
    static let wholeLimit = 100_000
    /// RN asks for up to 512 needs-you and 512 running cards on the first browse page (`rustShellQueries.ts:728-741`).
    public static let activeLimit = 512

    public private(set) var scope: Scope?
    public private(set) var threads: [ThreadSummary] = []
    /// Monotonic counter incremented on every `threads` assignment/clear so background projection
    /// keys stay O(1) and 100% immune to malloc buffer-address ABA reuse.
    public private(set) var threadsRevision: UInt64 = 0
    /// Rows the host query itself returned for the scope.
    public private(set) var hostCount = 0
    public private(set) var hasMore = false
    public private(set) var totalCount = 0
    public private(set) var isPending = false
    public private(set) var failed = false
    public private(set) var extra = 0

    @ObservationIgnored private var generation: UInt64 = 0

    public init() {}

    /// Remaining unread host rows for the scope, for the "Show more (N)" label.
    /// Accounts for unique rescued active rows (`max(hostCount, threads.count)`) so rescued active threads
    /// are never double-counted as still unloaded.
    /// When `hasMore` is true without a larger `totalCount`, returns `0` and `hasUnknownMore` is `true`
    /// so the footer reads `"Show more"` instead of a fake `"+1"`.
    public var unloadedCount: Int {
        guard hasMore else { return 0 }
        return max(0, totalCount - max(hostCount, threads.count))
    }

    /// True when the host indicates more rows exist without a known remaining count (`totalCount <= hostCount`).
    public var hasUnknownMore: Bool {
        hasMore && totalCount <= hostCount
    }

    /// RN asks for `max(50, limit + 50)` rows plus the Show more budget (`useThreadListV2.ts:160-168`).
    /// A list that the background fill keeps whole comes whole, because a page of it would hide what the shelf counts.
    public func requestLimit(pageLimit: Int, isWhole: Bool = false) -> Int {
        isWhole ? Self.wholeLimit : max(Self.pageStep, pageLimit + Self.pageStep) + extra
    }

    public func growBudget() {
        extra += Self.pageStep
    }

    /// A refresh in the same scope keeps the last ready page on screen until the new one arrives; a new scope or
    /// a failed page shows none (RN `useRustShellThreadListQuery`, `useRustShellQueries.ts:443-450`).
    /// Returns `true` strictly when this load committed fresh rows without cancellation, supersession, or failure.
    @discardableResult
    public func load(scope: Scope, pageLimit: Int, isWhole: Bool = false, fetch: Fetch) async -> Bool {
        let sameScope = scope == self.scope
        if !sameScope {
            self.scope = scope
            extra = 0
        }
        generation &+= 1
        let current = generation
        if !sameScope || failed {
            threads = []
            threadsRevision &+= 1
            hostCount = 0
            hasMore = false
            totalCount = 0
        }
        isPending = true
        failed = false
        let isBrowse = scope.query.isEmpty
        let limit = requestLimit(pageLimit: pageLimit, isWhole: isWhole && isBrowse)
        do {
            let page = try await fetchPage(scope: scope, runStates: nil, rootOnly: isBrowse, limit: limit, fetch: fetch)
            let active = isBrowse ? try await fetchActive(scope: scope, fetch: fetch) : []
            guard current == generation else { return false }
            // RN drops a cancelled response (`useRustShellQueries.ts:411-413`); the last page stays.
            guard !Task.isCancelled else {
                isPending = false
                return false
            }
            var seen = Set(page.items.map(\.id))
            threads = page.items + active.filter { seen.insert($0.id).inserted }
            threadsRevision &+= 1
            hostCount = page.items.count
            hasMore = page.hasMore
            totalCount = page.totalCount
            isPending = false
            return true
        } catch {
            guard current == generation else { return false }
            guard !Task.isCancelled else {
                isPending = false
                return false
            }
            threads = []
            threadsRevision &+= 1
            hostCount = 0
            hasMore = false
            totalCount = 0
            isPending = false
            failed = true
            return false
        }
    }

    /// RN keeps older active work on the first browse page: the needs-you and running indexes, each walked up to 512
    /// rows, scoped to the machine, never while searching (`rustShellQueries.ts:599-611,710-757`). Native has no
    /// needs-you index, so the host's `.needsApproval` run state stands in for it (missing host call: card `needsYou`
    /// filter).
    private func fetchActive(scope: Scope, fetch: Fetch) async throws -> [ThreadSummary] {
        var rows: [ThreadSummary] = []
        for state in [ThreadRunState.needsApproval, .running] {
            rows += try await fetchPage(
                scope: Scope(machineID: scope.machineID, query: ""),
                runStates: [state],
                rootOnly: true,
                limit: Self.activeLimit,
                fetch: fetch
            ).items
        }
        return rows
    }

    /// Follows the host cursor until `limit` rows (RN `queryPagedCardsFromRust` walks 256-row native pages).
    private func fetchPage(
        scope: Scope, runStates: Set<ThreadRunState>?, rootOnly: Bool, limit: Int, fetch: Fetch
    ) async throws -> ThreadPageResult {
        var items: [ThreadSummary] = []
        var seen = Set<String>()
        var cursor: String?
        var hasMore = false
        var total = 0
        repeat {
            let page = try await fetch(ThreadSearchQuery(
                query: scope.query, machineID: scope.machineID, runState: nil, runStates: runStates,
                ownedAgentsOnly: false, includeArchived: false, cursor: cursor, limit: limit - items.count,
                rootOnly: rootOnly))
            let before = items.count
            for item in page.items where items.count < limit && seen.insert(item.id).inserted {
                items.append(item)
            }
            // Rows past the limit stay on the host for the next Show more.
            hasMore = page.hasMore || !page.items.allSatisfy { seen.contains($0.id) }
            total = max(total, page.totalCount)
            cursor = page.nextCursor
            // A page with nothing new (empty or only rows already listed) ends the walk.
            if items.count == before { break }
        } while hasMore && cursor != nil && items.count < limit
        return ThreadPageResult(items: items, nextCursor: cursor, hasMore: hasMore, totalCount: total)
    }
}

/// The list footer (RN `ThreadListV2ShowMoreRow`, `thread-list-v2-group-rows.tsx:120-147`).
public struct ThreadListPaging: Equatable, Sendable {
    public let hidden: Int
    public let loading: Bool
    public let failed: Bool
    public let canShowLess: Bool
    public let offersMore: Bool
    public let hasUnknownMore: Bool
    /// The open shelf names its next step and what is left after the rows on screen, as web does.
    var step: Int?
    /// More may be left than the phone holds yet.
    var isAtLeast = false
    /// What is left of the number in the header of a project, also threads that are not on the phone yet. Else the hidden rows are left.
    var remaining: Int?
    private var left: Int { max(hidden, remaining ?? 0) }

    public init(
        hidden: Int,
        loading: Bool,
        failed: Bool,
        canShowLess: Bool,
        offersMore: Bool,
        hasUnknownMore: Bool = false
    ) {
        self.hidden = hidden
        self.loading = loading
        self.failed = failed
        self.canShowLess = canShowLess
        self.offersMore = offersMore
        self.hasUnknownMore = hasUnknownMore
    }

    public var label: String? {
        guard offersMore else { return nil }
        if loading { return GoatL10n.sourceText("Loading") }
        if failed { return GoatL10n.sourceText("Load failed · Retry") }
        if left > 0, let step { return GoatL10n.sourceText("Show \(min(left, step)) more") }
        if hidden > 0 { return GoatL10n.sourceText("Show more (\(hidden))") }
        if hasUnknownMore { return GoatL10n.sourceText("Show more") }
        return nil
    }

    var remainingLabel: String? {
        guard offersMore, !loading, !failed, let step, left > step else { return nil }
        return GoatL10n.sourceTextInContext("thread-list", "\("\(left)\(isAtLeast ? "+" : "")") left")
    }
}
