import XCTest
@testable import GoatMobileiOSCore

/// RN's meta line (`thread-list-v2-items.tsx:987-1262`): the project origin takes the flexible leading space
/// (`flex-1`, :999-1004), then the pull request badge (:1199-1238), then the environment label (:1240-1262), so the
/// badge sits at the trailing edge of the second line, never inline after a short origin in the middle of the row.
final class ThreadsRowMetaTests: XCTestCase {
    private func thread(remote: Bool = false) -> ThreadSummary {
        ThreadSummary(id: "t", title: "Keychain Cutover Contract", projectName: "p1", machineName: "mac-studio",
                      previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio",
                      projectID: "p1", projectWorkspaceRoot: "/Users/j/dev/goat")
    }

    func testTheOriginLeadsAndTheMachineFollowsTheBadge() {
        let meta = ThreadRowOrigin.meta(for: thread(), remoteMachineName: nil)
        XCTAssertEqual(meta.origin, "goat")
        XCTAssertEqual(meta.environment, "mac-studio")
        let remote = ThreadRowOrigin.meta(for: thread(), remoteMachineName: "macbookpro2")
        XCTAssertEqual(remote.environment, "macbookpro2", "RN shows the remote machine in place of the paired label")
    }

    func testAnUnknownProjectStillLeavesTheFlexibleOrigin() {
        let unknown = ThreadSummary(id: "u", title: "U", projectName: "", machineName: "mac-studio", previewText: "",
                                    runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio")
        let meta = ThreadRowOrigin.meta(for: unknown, remoteMachineName: nil)
        XCTAssertEqual(meta.origin, "", "RN keeps the empty flex-1 origin, so the badge still sits at the trailing edge")
        XCTAssertEqual(meta.environment, "mac-studio")
    }

    /// Review P2 (#6671): RN's host budget scope includes the project refs (`useRustShellQueries.ts:338-359`), so a project
    /// change asks for the base page again instead of the budget a Show more grew.
    @MainActor
    func testAProjectChangeAsksForTheBasePage() async {
        let host = ThreadsHostDouble { query in
            ThreadPageResult(items: query.runStates == nil ? (0..<60).map { ThreadListFixtures.thread("t\($0)") } : [],
                             nextCursor: "more", hasMore: query.runStates == nil, totalCount: 80)
        }
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.filter { $0.runStates == nil && $0.cursor == nil }.last?.limit, 130)
        vm.selectProject("goat")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.filter { $0.runStates == nil && $0.cursor == nil }.last?.limit, 60)
    }

    /// Review P1 (34ee945bdd): the tab reloads when `pageRequestKey` changes, and RN's request key includes the project
    /// refs (`useRustShellQueries.ts:350-363`); a project change at the default window must change the key, or the
    /// list sits on a stale page that reads as loading.
    @MainActor
    func testAProjectChangeChangesTheRequestKey() async {
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        let vm = ThreadListFixtures.viewModel()
        await vm.loadPage(fetch: host.fetch)
        let key = vm.pageRequestKey
        vm.selectProject("goat")
        XCTAssertNotEqual(vm.pageRequestKey, key)
    }
}
