import XCTest
@testable import GoatMobileiOSCore

/// R7-09: a refresh in the same scope keeps the last page on screen; a new scope or a failed page shows none
/// (RN `useRustShellQueries.ts:350-363,443-450`), and Priority holds wait for the page (`useThreadListV2.ts:292-296`).
@MainActor
final class ThreadsRefreshTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func twoRows() -> ThreadPageResult {
        ThreadPageResult(items: [F.thread("t0"), F.thread("t1")], nextCursor: nil, hasMore: false, totalCount: 2)
    }

    func testSameScopeRefreshKeepsThePreviousPage() async {
        let host = ThreadsHostDouble { _ in self.twoRows() }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        host.gateNext()
        let refresh = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        XCTAssertTrue(vm.pager.isPending)
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["t0", "t1"])
        host.release()
        await refresh.value
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["t0", "t1"])
    }

    func testANewScopeShowsNoRowsWhilePending() async {
        let host = ThreadsHostDouble { _ in self.twoRows() }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        host.gateNext()
        vm.selectMachine("mbp")
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        XCTAssertTrue(vm.listedThreads(snapshot: nil).isEmpty, "another machine's page never shows the old rows")
        host.release()
        await load.value
    }

    func testAFailedRefreshShowsNoRows() async {
        var fail = false
        let host = ThreadsHostDouble { _ in
            if fail { throw GoatCoreError.rpcFailure(message: "offline") }
            return self.twoRows()
        }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        fail = true
        await vm.loadPage(fetch: host.fetch)
        XCTAssertTrue(vm.listedThreads(snapshot: nil).isEmpty)
        XCTAssertTrue(vm.pager.failed)
    }

    func testPriorityRowsAreHeldOnlyOnceThePageArrives() async {
        let host = ThreadsHostDouble(gated: true) { _ in self.twoRows() }
        let vm = F.viewModel()
        let load = Task { await vm.loadPage(fetch: host.fetch) }
        await host.waitUntilRequested()
        vm.notePriorityRows(["t0": false])
        XCTAssertTrue(vm.priorityHolds.isEmpty, "a pending page does not hold rows")
        host.release()
        await load.value
        vm.notePriorityRows(["t0": false])
        XCTAssertEqual(Array(vm.priorityHolds.keys), ["t0"])
    }
}
