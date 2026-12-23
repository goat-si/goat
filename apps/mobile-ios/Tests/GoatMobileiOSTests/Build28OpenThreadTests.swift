import XCTest
@testable import GoatMobileiOSCore

/// Build 28 (audit P0-1): a new list of computers closes a thread only when the thread's own computer left the list.
@MainActor
final class Build28OpenThreadTests: XCTestCase {
    private let client = PreviewGoatCoreClient()

    private func machine(_ id: String) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "LAN", status: .online, activeThreadCount: 0)
    }

    /// The next answer of the core, shown.
    private func show(_ ids: [String], active: String?, in workspace: WorkspaceViewModel) async {
        let base = PreviewGoatCoreFixtures.sampleSnapshot
        client.snapshot = WorkspaceSnapshot(
            accountInitials: base.accountInitials, activeMachine: active.map(machine), machines: ids.map(machine), bots: [],
            threads: [], inboxItems: [], librarySections: base.librarySections
        )
        await workspace.refresh()
    }

    private func route(_ thread: String, on machine: String) -> GoatRoute {
        GoatRoute.thread(.existing(GoatThreadRef(environmentId: machine, threadId: thread)))
    }

    private func opened(on machine: String) -> WorkspaceViewModel {
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        XCTAssertTrue(workspace.navigator.openFromOutside(.detail(route("thr-1", on: machine))))
        XCTAssertEqual(workspace.selectedThreadID, "thr-1")
        return workspace
    }

    /// A link opened right after pairing, then an answer that was read before the computer was listed.
    func testAnAnswerFromBeforeThePairingKeepsTheThread() async {
        let workspace = opened(on: "env-new")
        let screen = workspace.detailViewModel(for: "thr-1", machineID: "env-new")
        await show([], active: nil, in: workspace)
        XCTAssertEqual(workspace.selectedThreadID, "thr-1")
        await show(["env-old"], active: "env-old", in: workspace)
        XCTAssertEqual(workspace.selectedThreadID, "thr-1", "another computer is listed first")
        XCTAssertEqual(workspace.navigator.selectedTab, .threads)
        XCTAssertTrue(workspace.detailViewModel(for: "thr-1", machineID: "env-new") === screen, "the open screen keeps its state")
    }

    /// The thread's computer is still there. Only the active one is another.
    func testAnotherActiveComputerKeepsTheThread() async {
        let workspace = opened(on: "env-new")
        await show(["env-old", "env-new"], active: "env-old", in: workspace)
        await show(["env-old", "env-new"], active: "env-new", in: workspace)
        XCTAssertEqual(workspace.selectedThreadID, "thr-1", "it became the thread's own computer")
        await workspace.selectMachine(id: "env-old")
        XCTAssertEqual(workspace.selectedThreadID, "thr-1", "the person picked another one")
        await show(["env-new"], active: "env-new", in: workspace)
        XCTAssertEqual(workspace.selectedThreadID, "thr-1", "the active one was removed, and it is not the thread's")
    }

    func testAListedComputerKeepsTheThread() async {
        let workspace = opened(on: "env-new")
        await show(["env-new"], active: "env-new", in: workspace)
        XCTAssertEqual(workspace.navigator.path.count, 1)
    }

    func testARemovedComputerClosesItsThread() async {
        let workspace = opened(on: "env-new")
        await show(["env-old", "env-new"], active: "env-old", in: workspace)
        let screen = workspace.detailViewModel(for: "thr-1", machineID: "env-new")
        await show(["env-old"], active: "env-old", in: workspace)
        XCTAssertNil(workspace.selectedThreadID, "the active computer never changed")
        XCTAssertFalse(workspace.detailViewModel(for: "thr-1", machineID: "env-new") === screen)
    }

    /// A thread opened from another one, each on its own computer.
    func testOnlyTheThreadsOfTheRemovedComputerClose() async {
        for (removed, left) in [("env-a", "thr-b"), ("env-b", "thr-a")] {
            let workspace = WorkspaceViewModel(client: client, identity: .preview)
            await show(["env-a", "env-b"], active: "env-a", in: workspace)
            workspace.navigator.path = [route("thr-a", on: "env-a"), route("thr-b", on: "env-b")]
            let kept = ["env-a", "env-b"].filter { $0 != removed }
            await show(kept, active: kept[0], in: workspace)
            XCTAssertEqual(workspace.navigator.path.compactMap { $0.threadRef?.threadId }, [left], "without \(removed)")
        }
    }
}
