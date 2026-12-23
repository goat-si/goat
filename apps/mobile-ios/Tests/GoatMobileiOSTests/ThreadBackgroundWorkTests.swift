import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadBackgroundWorkTests: XCTestCase {
    private func item(_ id: String, _ kind: ThreadBackgroundWork.Item.Kind, _ label: String, child: String? = nil, waiting: Bool = false) -> ThreadBackgroundWork.Item {
        .init(taskID: id, kind: kind, label: label, description: label, childThreadID: child, waiting: waiting)
    }

    func testEmptyAndPresentation() {
        XCTAssertNil(presentThreadBackgroundWork(.init(items: [], parentBusy: false, canOperateThread: true)))
        let items = [item("c", .command, "git status"), item("s", .subagent, "Search", child: "child", waiting: true),
                     item("pull-request-watch:repo#1", .monitor, "PR #1"), item("b", .backgroundTask, "background task")]
        let result = presentThreadBackgroundWork(.init(items: items, parentBusy: false, canOperateThread: true))!
        XCTAssertEqual(result.title, "Waiting on 1 subagent, 1 command, 1 monitor and 1 background task")
        XCTAssertEqual(result.rows.map(\.kindLabel), ["Subagent", "Command", "Monitor", "Background task"])
        XCTAssertEqual(result.rows.map(\.symbol), ["person.2", "terminal", "eye", "terminal"])
        XCTAssertEqual(result.rows.map(\.childThreadID), ["child", nil, nil, nil])
        XCTAssertEqual(presentThreadBackgroundWork(.init(items: [item("x", .command, "command")], parentBusy: false, canOperateThread: true))?.title, "Running a command")
        XCTAssertEqual(presentThreadBackgroundWork(.init(items: [item("m", .monitor, "Check build", waiting: true)], parentBusy: false, canOperateThread: true))?.title, "Waiting · Check build")
        XCTAssertEqual(presentThreadBackgroundWork(.init(items: [item("c", .command, "git status")], parentBusy: false, canOperateThread: true))?.title, "Running · git status")
    }

    func testRouteGatingAndEmptyState() {
        let model = ThreadBackgroundWorkViewModel(environmentID: "env", threadID: "parent", client: PreviewGoatCoreClient())
        model.receive(.init(items: [], parentBusy: false, canOperateThread: true))
        XCTAssertEqual(model.state, .empty)
        XCTAssertNil(backgroundWorkChildRoute(environmentID: "env", childThreadID: nil, canDraw: { _ in true }))
        XCTAssertNil(backgroundWorkChildRoute(environmentID: "env", childThreadID: "child", canDraw: { _ in false }))
        XCTAssertNotNil(backgroundWorkChildRoute(environmentID: "env", childThreadID: "child", canDraw: { _ in true }))
    }

    func testStopFanOutAndPartialFailure() async {
        let work = ThreadBackgroundWork(items: [item("a", .subagent, "Search", child: "child"), item("b", .subagent, "Search", child: "child")], parentBusy: false, canOperateThread: true)
        let calls = BackgroundStopCalls()
        let tasks = work.items.map { FloatingWorkingStatus.NamedStopTarget(kind: $0.kind.rawValue, childThreadID: $0.childThreadID, description: $0.label) }
        let result = await FloatingWorkingStatus.stopBackgroundTargets(parent: "parent", tasks: tasks, activeThreadBusy: false) { id in
            await calls.add(id)
            return id == "child" ? .init(failed: true, detail: "Denied") : .init(failed: false)
        }
        let ids = await calls.ids
        XCTAssertEqual(Set(ids), Set(["child", "parent"]))
        XCTAssertEqual(result.targetSummary, "Stopped 1 of 2; could not stop Search: Denied")
    }
}

private actor BackgroundStopCalls {
    var ids: [String] = []
    func add(_ id: String) { ids.append(id) }
}
