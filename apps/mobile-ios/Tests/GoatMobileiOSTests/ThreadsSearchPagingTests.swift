import XCTest
@testable import GoatMobileiOSCore

/// R7-08: search pages the host's matches with "Show more", "Loading" and "Load failed · Retry"
/// (RN `usePagedThreadList.ts:201-257`), lists an exact title match first and keeps host matches the palette scoring
/// rejects (`threadListV2.ts:556-568,621-636`).
@MainActor
final class ThreadsSearchPagingTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func titled(_ id: String, _ title: String) -> ThreadSummary {
        ThreadSummary(id: id, title: title, projectName: "goat", machineName: "mac-studio", previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false,
                      isArchived: false, machineID: "mac-studio")
    }

    private func searching(_ query: String) -> ThreadsViewModel {
        let vm = F.viewModel()
        vm.openSearch(entryOffset: nil)
        vm.searchQuery = query
        return vm
    }

    private func rowIDs(_ vm: ThreadsViewModel) -> [String] {
        vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil).rows.map(\.thread.id)
    }

    func testSearchPagesTheHostAndOffersShowMore() async {
        let host = ThreadsHostDouble { query in
            ThreadPageResult(items: (0..<min(query.limit, 60)).map { self.titled("t\($0)", "fix \($0)") },
                             nextCursor: nil, hasMore: true, totalCount: 80)
        }
        let vm = searching(" fix ")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.map(\.query), ["fix"])
        XCTAssertEqual(host.queries.map(\.limit), [60])
        XCTAssertTrue(host.queries.allSatisfy { $0.runStates == nil })
        XCTAssertTrue(host.queries.allSatisfy { !$0.rootOnly }, "search keeps folded children searchable")
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Show more (20)", "exact remaining host matches (80 - 60)")
        XCTAssertEqual(paging?.canShowLess, false)
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 10, "search pages the host only")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.last?.limit, 110)
    }

    func testSearchFailureReadsRetryAndAsksAgain() async {
        let host = ThreadsHostDouble { _ in throw GoatCoreError.rpcFailure(message: "offline") }
        let vm = searching("fix")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertTrue(vm.searchFailed)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Load failed · Retry")
        let key = vm.pageRequestKey
        vm.showMore()
        XCTAssertNotEqual(vm.pageRequestKey, key, "Retry asks the host again")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.map(\.limit), [60, 60])
    }

    func testPendingSearchReadsLoading() async {
        let host = ThreadsHostDouble(gated: true) { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        let vm = searching("fix")
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        XCTAssertTrue(vm.isSearchPending)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Loading")
        host.release()
        await load.value
        XCTAssertFalse(vm.isSearchPending)
    }

    func testExactTitleMatchListsFirst() async {
        let host = ThreadsHostDouble { _ in
            ThreadPageResult(items: [self.titled("a", "Fix login fix"), self.titled("b", "fixtures"), self.titled("c", "Fix")],
                             nextCursor: nil, hasMore: false, totalCount: 3)
        }
        let vm = searching("fix")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(rowIDs(vm).first, "c")
    }

    func testHostMatchesTheScoringRejectsStillList() async {
        let host = ThreadsHostDouble { _ in
            ThreadPageResult(items: [self.titled("body", "Release notes"), self.titled("title", "Keychain prompt")],
                             nextCursor: nil, hasMore: false, totalCount: 2)
        }
        let vm = searching("keychain")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(rowIDs(vm), ["title", "body"], "a message-only host match lists after the ranked rows")

        let onlyBody = ThreadsHostDouble { _ in
            ThreadPageResult(items: [self.titled("x", "Release notes"), self.titled("y", "Weekly sync")],
                             nextCursor: nil, hasMore: false, totalCount: 2)
        }
        let other = searching("zzqx")
        await other.loadPage(fetch: onlyBody.fetch)
        XCTAssertEqual(rowIDs(other), ["x", "y"], "the host's page stays when scoring matches nothing")
    }

    func testSearchWithUnknownTotalShowsPlainShowMore() async {
        let host = ThreadsHostDouble { _ in
            ThreadPageResult(items: [self.titled("t0", "fix")], nextCursor: "next", hasMore: true, totalCount: 0)
        }
        let vm = searching("fix")
        await vm.loadPage(fetch: host.fetch)
        let paging = vm.paging(layout: vm.layout(threads: vm.listedThreads(snapshot: nil), selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Show more")
        XCTAssertEqual(paging?.hasUnknownMore, true)
        XCTAssertEqual(paging?.hidden, 0)
    }

    func testPreviewClientCursorPageTwoSlicesPageTwoMatchesDirectly() async throws {
        let page1 = (0..<10).map { titled("p1-\($0)", "fix alpha \($0)") }
        let page2 = (0..<4).map { titled("p2-\($0)", "fix alpha page2 \($0)") }
        let client = PreviewGoatCoreClient(
            snapshot: WorkspaceSnapshot(
                accountInitials: "J", activeMachine: nil, machines: [], bots: [],
                threads: page1, inboxItems: [], librarySections: []
            ),
            page2Threads: page2,
            messagesByThreadID: [:]
        )
        let first = try await client.searchThreads(query: ThreadSearchQuery(query: "fix", limit: 10, rootOnly: false))
        XCTAssertEqual(first.items.map(\.id), page1.map(\.id))
        XCTAssertEqual(first.nextCursor, "cursor-page-2")
        XCTAssertTrue(first.hasMore)
        XCTAssertEqual(first.totalCount, 14)

        let second = try await client.searchThreads(
            query: ThreadSearchQuery(query: "fix", cursor: "cursor-page-2", limit: 2, rootOnly: false)
        )
        XCTAssertEqual(second.items.map(\.id), ["p2-0", "p2-1"])
        XCTAssertTrue(second.hasMore)
        XCTAssertEqual(second.totalCount, 14)
    }
}
