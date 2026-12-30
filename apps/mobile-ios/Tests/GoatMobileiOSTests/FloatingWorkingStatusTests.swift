import XCTest
@testable import GoatMobileiOSCore

private actor FloatingStopCalls {
    private(set) var ids: [String] = []
    func record(_ id: String) { ids.append(id) }
}

@MainActor
final class FloatingWorkingStatusTests: XCTestCase {

    func testBackgroundStopTargetsDeduplicateChildrenAndKeepParent() {
        let tasks: [FloatingWorkingStatus.StopTarget] = [
            .init(kind: "subagent", childThreadID: "child-1"),
            .init(kind: "subagent", childThreadID: "child-1"),
            .init(kind: "subagent", childThreadID: "child-2"),
        ]
        XCTAssertEqual(FloatingWorkingStatus.backgroundStopThreadIDs(parent: "parent", tasks: tasks, activeThreadBusy: false),
                       ["child-1", "child-2", "parent"])
        XCTAssertEqual(FloatingWorkingStatus.backgroundStopThreadIDs(parent: "parent", tasks: tasks, activeThreadBusy: true), ["parent"])
        XCTAssertEqual(FloatingWorkingStatus.backgroundStopThreadIDs(parent: "parent", tasks: [.init(kind: "command", childThreadID: nil)], activeThreadBusy: false), ["parent"])
    }

    func testBackgroundStopDispatchesAllTargetsAndReportsFailure() async {
        let calls = FloatingStopCalls()
        let tasks: [FloatingWorkingStatus.NamedStopTarget] = [
            .init(kind: "subagent", childThreadID: "child-1", description: "Worker 1"),
            .init(kind: "subagent", childThreadID: "child-2", description: "Worker 2"),
        ]
        let outcome = await FloatingWorkingStatus.stopBackgroundTargets(parent: "parent", tasks: tasks, activeThreadBusy: false) { id in
            await calls.record(id)
            return .init(failed: id == "child-2")
        }
        let ids = await calls.ids
        XCTAssertEqual(Set(ids), Set(["child-1", "child-2", "parent"]))
        XCTAssertEqual(ids.count, 3)
        XCTAssertEqual(outcome.targetSummary, "Stopped 2 of 3; could not stop Worker 2")
    }
}
