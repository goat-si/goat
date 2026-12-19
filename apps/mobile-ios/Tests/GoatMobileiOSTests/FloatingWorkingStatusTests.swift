import XCTest
@testable import GoatMobileiOSCore

private actor FloatingStopCalls {
    private(set) var ids: [String] = []
    func record(_ id: String) { ids.append(id) }
}

@MainActor
final class FloatingWorkingStatusTests: XCTestCase {
    func testConnectionAndStopPrecedeBlockingRequests() {
        var input = FloatingWorkingStatusInput()
        input.connection = .offline
        input.runStop = .unresponsive
        input.pendingApproval = true
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.label, "You are offline")
        input.connection = .connected
        input.canForceStop = true
        input.forceStopSupported = true
        let status = FloatingWorkingStatus.resolve(input)
        XCTAssertEqual(status?.label, "Not responding to Stop")
        XCTAssertEqual(status?.action, .forceStop)
        input.forceStopping = true
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.actionDisabled, true)
        input.runStop = nil
        XCTAssertNil(FloatingWorkingStatus.resolve(input))
    }

    func testPreparationChildAndPiPriority() {
        var input = FloatingWorkingStatusInput()
        input.preparing = true
        input.children = [.init(title: "Worker", hasPendingApprovals: true)]
        input.piTexts = ["ready"]
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.label, "Starting…")
        input.preparing = false
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.accessibilityLabel, "Open approval from Worker")
        input.children = []
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.label, "Pi · ready")
    }

    func testBackgroundFitsAndPreemptsPiOnly() {
        var input = FloatingWorkingStatusInput()
        input.background = .init(title: "Waiting · Watching pull request #42", waiting: true,
                                 items: [.init(taskId: "pull-request-watch:github.com/acme/app#42", kind: "monitor", label: "Watching pull request #42")])
        input.availableWidth = 390
        input.piTexts = ["ready"]
        let status = FloatingWorkingStatus.resolve(input)
        XCTAssertEqual(status?.label, "Waiting · PR #42")
        XCTAssertEqual(status?.backgroundIcon, .eye)
        XCTAssertEqual(status?.action, .background)
        XCTAssertEqual(status?.secondaryAction, .stop)
        XCTAssertEqual(status?.piSegment, "Pi · ready")
        XCTAssertEqual(FloatingWorkingStatus.piExtensionForControl(status: status, texts: ["ready"]), "Pi · ready")
        XCTAssertEqual(status?.placement, .capsule)
        input.availableWidth = 100
        let narrow = FloatingWorkingStatus.resolve(input)
        // RN keeps the Pi status in the capsule and moves only the work to the card (floating-working-status.ts:515-519).
        XCTAssertEqual(narrow?.kind, .extensionStatus)
        XCTAssertEqual(narrow?.placement, .capsule)
        XCTAssertEqual(narrow?.cardBackgroundItems.map(\.label), ["Watching pull request #42"])
        input.pendingApproval = true
        XCTAssertNil(FloatingWorkingStatus.resolve(input))
    }

    func testCapsuleWidthReserves() {
        var input = FloatingWorkingStatusInput()
        input.availableWidth = 390
        input.agentsLabel = "1/1"
        input.queuedCount = 1
        XCTAssertTrue(FloatingWorkingStatus.canFitBackground(input))
        input.availableWidth = 260
        input.showScrollToEnd = true
        input.devicePreviewCount = 1
        input.browserTabCount = 1
        XCTAssertFalse(FloatingWorkingStatus.canFitBackground(input))
    }

    func testGoalUsageMatchesRN() {
        let goal = FloatingWorkingStatus.Goal(objective: "Align mobile composer status", state: .active,
                                              tokensUsed: 12_000, tokenBudget: 50_000,
                                              timeUsedSeconds: 180, checks: 2)
        let active = FloatingWorkingStatus.goal(goal, working: true)
        XCTAssertEqual(active.label, "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks")
        XCTAssertEqual(active.accessibilityLabel, active.label + ": Align mobile composer status")
        XCTAssertEqual(FloatingWorkingStatus.goal(goal).label, "Goal set · 12k / 50k tokens · 3m 0s · 2 checks")
    }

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

    func testBackgroundStopFailureSummary() {
        let outcomes: [FloatingWorkingStatus.StopOutcome] = [
            .init(label: "Worker 1", failed: false),
            .init(label: "Worker 2", failed: true, detail: "boom"),
            .init(label: "this thread", failed: false),
        ]
        XCTAssertEqual(FloatingWorkingStatus.backgroundStopSummary(outcomes),
                       "Stopped 2 of 3; could not stop Worker 2: boom")
        XCTAssertNil(FloatingWorkingStatus.backgroundStopSummary([.init(label: "Worker", failed: true, interrupted: true)]))
    }

    func testWorkingAndCompactingLabels() {
        let start = Date(timeIntervalSince1970: 100)
        XCTAssertEqual(FloatingWorkingStatus.working(startedAt: start, now: start.addingTimeInterval(61), turnEnded: false)?.label, "Working 1m 01s")
        XCTAssertNil(FloatingWorkingStatus.working(startedAt: start, now: start, turnEnded: true))
        XCTAssertEqual(FloatingWorkingStatus.compacting().accessibilityLabel, "Compacting")
        XCTAssertEqual(FloatingWorkingStatus.piExtensionForControl(status: FloatingWorkingStatus.compacting(), texts: ["ready"]), "Pi · ready")
    }

    func testManualPullRequestWatchIsIncludedOnlyForIdleThread() {
        var input = FloatingWorkingStatusInput()
        input.availableWidth = 390
        input.pullRequests = [.init(host: "github.com", repository: "acme/goat", number: 99,
                                    checksPending: false, reviewRequired: true)]
        XCTAssertEqual(FloatingWorkingStatus.resolve(input)?.label, "Waiting · PR #99 review")
        input.activeThreadBusy = true
        XCTAssertNil(FloatingWorkingStatus.resolve(input))
        input.activeThreadBusy = false
        input.pullRequests[0].automatic = true
        XCTAssertNil(FloatingWorkingStatus.resolve(input))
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
