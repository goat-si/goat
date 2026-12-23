import Foundation

/// Scrolling up: the pages before the ones on screen.
extension ThreadDetailViewModel {
    /// Pages read in one go while none of them shows a row. The next scroll goes on from there.
    static let maxPagesWithoutRows = 12
    private static let largestPage = 500
    private static let smallestPage = 10

    /// Loads the next older page of log lines (`read_page` with `before: oldestHistorySeq`) and prepends
    /// them into `loadState` without resetting `feedState.disclosure`. Returns `true` when older lines loaded.
    @discardableResult
    public func loadOlderHistory(limit: Int = ThreadHistoryPageMerger.defaultPageLimit) async -> Bool {
        // The lines behind the first page may already be on their way.
        if let filling = opening.filling, await filling.value { return true }
        guard !isLoadingOlderHistory else { return false }
        guard case .loaded(let current) = loadState,
              current.hasMoreHistory,
              let paginator = ThreadHistoryPaginationClientResolver.resolve(client) else {
            return false
        }
        // At line 1 of a fork the conversation goes on in the thread it came from.
        let beforeSeq = current.oldestHistorySeq ?? 1
        isLoadingOlderHistory = true
        olderHistoryError = nil
        let explicitGen = explicitLoadGeneration
        let requested = beginSnapshotRequest()
        let asked = min(limit, olderPages.limitAfterTimeout ?? limit)
        defer { isLoadingOlderHistory = false }
        do {
            let page = try await paginator.loadOlderThreadHistory(
                threadID: threadID,
                machineID: machineID ?? current.summary.machineID,
                beforeSeq: beforeSeq,
                limit: asked
            )
            guard explicitGen == explicitLoadGeneration else { return false }
            olderPages.limitAfterTimeout = nil
            // A refresh still on its way knows nothing of this page and is dropped. Its news come with another one.
            let overtakesRefresh = opening.isRequesting
            silentRefreshGeneration &+= 1
            applyLoadedDetail(page.detail, requestedAt: requested)
            if overtakesRefresh { requestLiveRefresh(debounceMs: 150) }
            return page.loadedLineCount > 0
        } catch {
            guard explicitGen == explicitLoadGeneration else { return false }
            if Self.isCancellation(error) { return false }
            // A page that did not arrive in time is asked for again in a smaller size.
            if ThreadOpenFailure(error).kind == .slow { olderPages.limitAfterTimeout = max(Self.smallestPage, asked / 4) }
            olderPages.failedSocketID = currentSocketID
            olderHistoryError = olderHistoryMessage(error)
            return false
        }
    }

    /// Loads older pages until the feed shows something new above the row being read. A long turn is hundreds of lines behind one
    /// "Worked for" row, and a page of those changes nothing the reader could scroll to. Nil when no older line loaded.
    @discardableResult
    func loadOlderHistory(until look: @MainActor () -> ThreadOlderPageLook) async -> ThreadOlderPageLook? {
        var limit = ThreadHistoryPageMerger.defaultPageLimit, seen: ThreadOlderPageLook?
        for _ in 0..<Self.maxPagesWithoutRows {
            guard await loadOlderHistory(limit: limit) else { break }
            seen = look()
            guard seen == .sameRows, hasMoreHistory, !Task.isCancelled else { break }
            limit = min(Self.largestPage, limit * 2)
        }
        return seen
    }

    /// A page that failed on a connection that is gone is tried again on the new one, without a tap.
    func clearOlderHistoryErrorOnNewSocket() {
        guard olderHistoryError != nil, let socketID = currentSocketID, socketID != olderPages.failedSocketID else { return }
        olderHistoryError = nil
    }

    private var currentSocketID: String? {
        guard case .up(let socketID)? = opening.client?.threadSocketStatus(threadID: threadID, machineID: machineID) else { return nil }
        return socketID
    }
}

/// What the feed shows after an older page.
enum ThreadOlderPageLook: Equatable {
    case sameRows
    case newRows
    /// The reader scrolled on, so nobody waits for older rows.
    case readerLeft
}

/// What the last older page says about the next one.
struct ThreadOlderPagesState {
    /// A smaller size after a page that did not arrive in time.
    var limitAfterTimeout: Int?
    /// The connection the last page failed on; nil when there was none.
    var failedSocketID: String?
}
