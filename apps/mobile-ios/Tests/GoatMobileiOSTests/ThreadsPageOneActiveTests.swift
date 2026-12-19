import XCTest
@testable import GoatMobileiOSCore

/// Page 1 keeps every needs-you and running thread (RN `queryRustShellThreadPage` unions up to 512 of each,
/// `rustShellQueries.ts:710-760`) and the rows RN exempts from the page: held Priority rows, the selected thread and
/// queued sends (`threadListV2.ts:537-552`).
@MainActor
final class ThreadsPageOneActiveTests: XCTestCase {
    private typealias F = ThreadListFixtures

    func testBrowsePageOneUnionsNeedsYouAndRunningThreads() async {
        let host = ThreadsHostDouble { query in
            if query.runStates == [.needsApproval] {
                return ThreadPageResult(items: [F.thread("old-approval", runState: .needsApproval)], nextCursor: nil,
                                        hasMore: false, totalCount: 1)
            }
            if query.runStates == [.running] {
                return ThreadPageResult(items: [F.thread("old-run", runState: .running), F.thread("t0", runState: .running)],
                                        nextCursor: nil, hasMore: false, totalCount: 2)
            }
            return ThreadPageResult(items: [F.thread("t0", runState: .running), F.thread("t1")], nextCursor: nil,
                                    hasMore: false, totalCount: 2)
        }
        let vm = F.viewModel()
        vm.selectMachine("mac-studio")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["t0", "t1", "old-approval", "old-run"])
        let active = host.queries.filter { $0.runStates != nil }
        XCTAssertEqual(active.map(\.limit), [512, 512])
        XCTAssertEqual(Set(active.compactMap(\.machineID)), ["mac-studio"])
        XCTAssertEqual(vm.pager.hostCount, 2, "union rows do not count toward Show more")
    }

    func testSearchDoesNotUnionActiveThreads() async {
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        let pager = ThreadListPager()
        await pager.load(scope: .init(machineID: nil, query: "fix"), pageLimit: 10, fetch: host.fetch)
        XCTAssertTrue(host.queries.allSatisfy { $0.runStates == nil })
    }

    func testHeldSelectedAndQueuedThreadsJoinTheBrowsePage() async {
        let host = ThreadsHostDouble { query in
            ThreadPageResult(items: query.runStates == nil ? [F.thread("t0")] : [], nextCursor: nil, hasMore: false,
                             totalCount: 1)
        }
        let vm = F.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.notePriorityRows(["held"])
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J", activeMachine: nil, machines: [], bots: [],
            threads: [F.thread("held"), F.thread("selected"), F.thread("other"), F.thread("gone", archived: true)],
            inboxItems: [], librarySections: [])
        let listed = vm.listedThreads(snapshot: snapshot, selectedThreadID: "selected").map(\.id)
        XCTAssertEqual(listed, ["t0", "held", "selected"])
    }
}
