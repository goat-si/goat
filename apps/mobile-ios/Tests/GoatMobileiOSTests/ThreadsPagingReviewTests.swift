import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 of the pass 7 paging slice, each against RN at 17535a5d70.
@MainActor
final class ThreadsPagingReviewTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func snapshot(_ threads: [ThreadSummary]) -> WorkspaceSnapshot {
        WorkspaceSnapshot(accountInitials: "J", activeMachine: nil, machines: [], bots: [], threads: threads,
                          inboxItems: [], librarySections: [])
    }

    /// RN asks again when the store changes (`storeRevision` in the request key, `useRustShellQueries.ts:360-363`).
    func testAWorkspaceChangeAsksTheHostAgain() {
        let vm = F.viewModel()
        vm.noteWorkspace(snapshot([F.thread("a")]))
        let key = vm.pageRequestKey
        vm.noteWorkspace(snapshot([F.thread("a")]))
        XCTAssertEqual(vm.pageRequestKey, key, "the same threads do not reload")
        vm.noteWorkspace(snapshot([F.thread("a", runState: .running)]))
        XCTAssertNotEqual(vm.pageRequestKey, key)
    }

    /// RN walks each active index's cursor up to 512 rows (`rustShellQueries.ts:599-611,728-740`).
    func testTheActiveUnionFollowsTheCursor() async {
        let host = ThreadsHostDouble { query in
            guard query.runStates == [.running] else {
                return ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0)
            }
            return query.cursor == nil
                ? ThreadPageResult(items: [F.thread("r1", runState: .running)], nextCursor: "c1", hasMore: true, totalCount: 2)
                : ThreadPageResult(items: [F.thread("r2", runState: .running)], nextCursor: nil, hasMore: false, totalCount: 2)
        }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["r1", "r2"])
        XCTAssertEqual(host.queries.filter { $0.runStates == [.running] }.map(\.limit), [512, 511])
    }

    /// RN shows an empty, pending page as soon as the scope changes (`useRustShellQueries.ts:443-450`).
    func testANewScopeHidesTheOldRowsBeforeItsLoadStarts() async {
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: [F.thread("t0")], nextCursor: nil, hasMore: false, totalCount: 1) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.selectMachine("mbp")
        XCTAssertTrue(vm.listedThreads(snapshot: nil).isEmpty)
        let paging = vm.paging(layout: vm.layout(threads: [], selectedThreadID: nil))
        XCTAssertEqual(paging?.label, "Loading")
    }

    /// RN drops a cancelled response (`useRustShellQueries.ts:395-413`).
    func testACancelledLoadLeavesThePageAlone() async {
        var rows = [F.thread("t0")]
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: rows, nextCursor: nil, hasMore: false, totalCount: rows.count) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        rows = [F.thread("late")]
        host.gateNext()
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        load.cancel()
        host.release()
        await load.value
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["t0"])
        XCTAssertFalse(vm.pager.isPending)
    }

    /// RN resets the window when the machine or project changes (`usePagedThreadList.ts:79-83`).
    func testAMachineOrProjectChangeResetsTheWindow() async {
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 30)
        vm.selectMachine("mbp")
        XCTAssertEqual(vm.pageLimit, 10)
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        vm.selectProject("goat")
        XCTAssertEqual(vm.pageLimit, 10)
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        vm.selectProject("goat")
        XCTAssertEqual(vm.pageLimit, 30, "choosing the same project keeps the window")
    }
}
