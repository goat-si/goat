import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 P2s: projects are keyed by environment and id (`threadListV2.ts:476-500`), and the row time changes
/// exactly when its label does (`msUntilRelativeTimeChange`, `lib/time.ts:32-44`).
@MainActor
final class ThreadsRowReviewTests: XCTestCase {
    private func thread(_ id: String, machine: String, projectID: String, root: String) -> ThreadSummary {
        ThreadSummary(id: id, title: "T", projectName: projectID, machineName: machine, previewText: "", runState: .idle,
                      unreadCount: 0, isPinned: false, machineID: machine, projectID: projectID, projectWorkspaceRoot: root)
    }

    func testTheSameProjectIDOnTwoMachinesIsTwoProjects() {
        let vm = ThreadListFixtures.viewModel()
        let threads = [
            thread("a", machine: "mac-studio", projectID: "p1", root: "/Users/j/goat"),
            thread("b", machine: "mbp", projectID: "p1", root: "/Users/j/pen"),
        ]
        let options = vm.projectOptions(from: threads)
        XCTAssertEqual(options.map(\.key), ["mac-studio:p1", "mbp:p1"])
        vm.selectProject("mbp:p1")
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.thread.id), ["b"])
    }

    func testTheTimeChangesExactlyWhenItsLabelDoes() {
        let updated = Date(timeIntervalSince1970: 1_000)
        let next = { (elapsed: TimeInterval) in
            ThreadRelativeTime.nextChange(since: updated, now: updated.addingTimeInterval(elapsed))?
                .timeIntervalSince(updated)
        }
        XCTAssertEqual(next(10), 60)
        XCTAssertEqual(next(61), 120)
        XCTAssertEqual(next(3_600 + 5), 7_200, "hours change on the hour after the update")
        XCTAssertEqual(next(86_400 * 3 + 5), 86_400 * 4)
        XCTAssertNil(ThreadRelativeTime.nextChange(since: nil, now: updated))
    }

    /// Fix-check: a pull request linked or unlinked in a sheet or screen over the list reaches the row when the list
    /// comes back into view, with the threads unchanged.
    func testComingBackToTheListReloadsTheRowData() {
        let vm = ThreadListFixtures.viewModel()
        let rows = [thread("a", machine: "mac-studio", projectID: "p1", root: "/Users/j/goat")]
        let key = vm.rowDataKey(threads: rows)
        vm.noteNavigation(presentations: 1, pathDepth: 0)
        XCTAssertEqual(vm.rowDataKey(threads: rows), key, "opening a sheet does not reload")
        vm.noteNavigation(presentations: 0, pathDepth: 0)
        XCTAssertNotEqual(vm.rowDataKey(threads: rows), key, "closing it does")
        let closed = vm.rowDataKey(threads: rows)
        vm.noteNavigation(presentations: 0, pathDepth: 1)
        vm.noteNavigation(presentations: 0, pathDepth: 0)
        XCTAssertNotEqual(vm.rowDataKey(threads: rows), closed, "popping a pushed screen does too")
    }

    /// Fix-check (b): RN resolves Request before Waiting (`threadListPriority.ts:36-59`), so a Request thread whose
    /// runtime waits stays unranked; a waiting runtime lifts only a thread the host calls ready.
    func testAWaitingRuntimeDoesNotRankARequest() {
        let waiting = ThreadListLifecycle(isWaiting: true)
        let request = ThreadSummary(id: "r", title: "R", projectName: "", machineName: "", previewText: "",
                                    runState: .idle, unreadCount: 0, isPinned: false, status: .request)
        XCTAssertNil(ThreadListPartition.priorityRank(request, lifecycle: waiting, settled: false, heldSettled: nil))
        let ready = ThreadSummary(id: "d", title: "D", projectName: "", machineName: "", previewText: "",
                                  runState: .idle, unreadCount: 0, isPinned: false, status: .ready)
        XCTAssertEqual(ThreadListPartition.priorityRank(ready, lifecycle: waiting, settled: false, heldSettled: nil), 1)
    }
}
