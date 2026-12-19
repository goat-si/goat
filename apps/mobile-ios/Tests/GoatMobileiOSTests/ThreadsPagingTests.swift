import XCTest
@testable import GoatMobileiOSCore

/// R7-07: the Threads list pages through the host (RN `usePagedThreadList.ts`, `useRustShellQueries.ts`): the first
/// request asks for max(50, 10 + 50) rows, each Show more adds 20 window rows and 50 host rows, and the footer reads
/// "Show more ({count})", "Loading" or "Load failed · Retry".
@MainActor
final class ThreadsPagingTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func page(_ count: Int, total: Int? = nil, more: Bool = false) -> ThreadPageResult {
        ThreadPageResult(items: (0..<count).map { F.thread("t\($0)") }, nextCursor: more ? "next" : nil,
                         hasMore: more, totalCount: total ?? count)
    }

    func testFirstPageAsksForSixtyRowsAndOffersShowMore() async {
        let host = ThreadsHostDouble { _ in self.page(60, total: 80, more: true) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        let browse = host.queries.filter { $0.runStates == nil }
        XCTAssertEqual(browse.map(\.limit), [60])
        XCTAssertEqual(browse.first?.query, "")
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Show more (51)", "50 rows past the window, and RN counts an unfinished host page as one (usePagedThreadList.ts:222-226)")
        XCTAssertFalse(vm.showLessAvailable)
    }

    func testShowMoreGrowsTheWindowAndTheHostRequest() async {
        let host = ThreadsHostDouble { _ in self.page(60, more: true) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 30)
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.filter { $0.cursor == nil && $0.runStates == nil }.map(\.limit), [60, 130],
                       "each load starts with the full budget")
        XCTAssertTrue(vm.showLessAvailable)
        vm.showLess()
        XCTAssertEqual(vm.pageLimit, 10)
    }

    func testAFailedPageOffersRetryWithoutGrowing() async {
        let host = ThreadsHostDouble { _ in throw GoatCoreError.rpcFailure(message: "offline") }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Load failed · Retry")
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 10, "a retry asks for the same page")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.map(\.limit), [60, 60])
    }

    func testAPendingPageReadsLoading() async {
        let host = ThreadsHostDouble(gated: true) { _ in self.page(5) }
        let vm = F.viewModel()
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Loading")
        host.release()
        await load.value
        XCTAssertNil(vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil)),
                     "nothing more to show")
    }

    func testTheMachineFilterScopesTheHostRequest() async {
        let host = ThreadsHostDouble { _ in self.page(3) }
        let vm = F.viewModel()
        vm.selectMachine("mbp")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.first?.machineID, "mbp")
    }
}

/// Records host thread queries; a gated double holds the first request (or the next one after `gateNext()`)
/// until released (no sleeps).
@MainActor
final class ThreadsHostDouble {
    private(set) var queries: [ThreadSearchQuery] = []
    private let respond: (ThreadSearchQuery) throws -> ThreadPageResult
    private var gated: Bool
    private var armedAt = 0
    private var gate: CheckedContinuation<Void, Never>?
    private var requested: CheckedContinuation<Void, Never>?

    init(gated: Bool = false, respond: @escaping (ThreadSearchQuery) throws -> ThreadPageResult) {
        self.gated = gated
        self.respond = respond
    }

    var fetch: @MainActor (ThreadSearchQuery) async throws -> ThreadPageResult {
        { [self] query in
            queries.append(query)
            if gated {
                gated = false
                requested?.resume()
                requested = nil
                await withCheckedContinuation { gate = $0 }
            }
            return try respond(query)
        }
    }

    func waitUntilRequested() async {
        if queries.count > armedAt { return }
        await withCheckedContinuation { requested = $0 }
    }

    /// Holds the next request until `release()`.
    func gateNext() {
        gated = true
        armedAt = queries.count
    }

    func release() {
        gate?.resume()
        gate = nil
    }
}
