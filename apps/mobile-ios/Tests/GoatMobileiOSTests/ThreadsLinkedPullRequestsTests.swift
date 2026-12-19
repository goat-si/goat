import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 P1: `FfiThreadSummary` has no pull requests, so the list loads each listed thread's links through
/// `loadThreadLinkedPullRequests` (a call the client has) and the badge reads those; a failed load shows no badge.
@MainActor
final class ThreadsLinkedPullRequestsTests: XCTestCase {
    private func thread(_ id: String) -> ThreadSummary {
        ThreadSummary(id: id, title: "T", projectName: "", machineName: "", previewText: "", runState: .idle,
                      unreadCount: 0, isPinned: false, machineID: "mac-studio")
    }

    func testTheListLoadsLinkedPullRequestsForItsRows() async {
        let client = PreviewGoatCoreClient()
        let vm = ThreadListFixtures.viewModel()
        await vm.loadLinkedPullRequests(threads: [thread("thr-ios-scaffold"), thread("thr-pen-route")], client: client)
        XCTAssertEqual(vm.linkedPullRequests["thr-ios-scaffold"]?.map(\.number), [6528, 6539], "Preview seeds a two-layer stack")
        XCTAssertEqual(vm.linkedPullRequests["thr-pen-route"], [], "a thread with no links has none")
        let badge = ThreadRowPullRequest.resolve(for: thread("thr-ios-scaffold"),
                                                 links: vm.linkedPullRequests["thr-ios-scaffold"] ?? [],
                                                 canOpen: { _ in true })
        XCTAssertEqual(badge?.badge.label, "2")
    }

    func testAFailedLoadShowsNoBadge() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .rpcFailure(message: "offline")
        let vm = ThreadListFixtures.viewModel()
        await vm.loadLinkedPullRequests(threads: [thread("thr-ios-scaffold")], client: client)
        XCTAssertNil(vm.linkedPullRequests["thr-ios-scaffold"])
    }

    /// Review round 2 P1: a link made after the list loaded shows once the list refreshes or the workspace changes,
    /// with the thread ids unchanged (RN re-reads the thread shell on every update).
    func testARefreshPicksUpALinkOnAnUnchangedThread() async throws {
        let client = PreviewGoatCoreClient()
        let vm = ThreadListFixtures.viewModel()
        let rows = [thread("thr-pen-route")]
        await vm.refreshRowData(threads: rows, client: client)
        XCTAssertEqual(vm.linkedPullRequests["thr-pen-route"], [])
        _ = try await client.linkThreadPullRequest(
            thread: GoatThreadRef(environmentId: "mac-studio", threadId: "thr-pen-route"),
            input: "https://github.com/goat-si/goat/pull/6528")
        await vm.refreshRowData(threads: rows, client: client)
        XCTAssertEqual(vm.linkedPullRequests["thr-pen-route"]?.count, 1, "the new link reaches the row")

        let key = vm.rowDataKey(threads: rows)
        vm.noteWorkspace(WorkspaceSnapshot(accountInitials: "J", activeMachine: nil, machines: [], bots: [],
                                           threads: [thread("thr-pen-route").renamed("Renamed")], inboxItems: [],
                                           librarySections: []))
        XCTAssertNotEqual(vm.rowDataKey(threads: rows), key, "a workspace update reloads the row data")
    }
}
