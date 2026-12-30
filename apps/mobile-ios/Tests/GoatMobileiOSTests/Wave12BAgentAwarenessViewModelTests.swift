import Foundation
import XCTest

@testable import GoatMobileiOSCore

@MainActor
final class Wave12BAgentAwarenessViewModelTests: XCTestCase {
    final class Box {
        var stops: [AgentStopTarget] = []
        var opens: [AgentOpenTarget] = []
    }

    private func ms(_ value: Double) -> Date { Date(timeIntervalSince1970: value / 1000) }

    private func agent(
        id: String = "a1",
        title: String? = "Parser",
        status: AgentStatus = .running,
        childThreadID: String? = "child-1",
        remoteHost: String? = nil,
        remoteThreadID: String? = nil,
        origin: AgentOrigin = .appOwned,
        result: String? = nil,
        runID: String? = "run-1"
    ) -> AgentSnapshot {
        AgentSnapshot(
            id: id,
            threadID: "t-parent",
            runID: runID,
            title: title,
            prompt: "prompt",
            status: status,
            progress: nil,
            result: result,
            childThreadID: childThreadID,
            remoteHost: remoteHost,
            remoteThreadID: remoteThreadID,
            workflowName: nil,
            isWorkflow: false,
            origin: origin,
            driver: nil,
            nativeTaskID: nil,
            nativeRefStrong: false,
            startedAt: ms(1_000),
            completedAt: status.isTerminal ? ms(2_000) : nil,
            updatedAt: ms(2_000)
        )
    }

    private func model(box: Box = Box()) -> (AgentAwarenessViewModel, Box) {
        let vm = AgentAwarenessViewModel(
            environmentID: "env",
            resolveHost: { $0 == "pen" ? "env-pen" : nil },
            onStop: { box.stops.append($0) },
            onOpenThread: { box.opens.append($0) }
        )
        vm.runs = [AgentRun(id: "run-1", status: .running, ordinal: 1, startedAt: Date(timeIntervalSince1970: 1))]
        return (vm, box)
    }

    func testStopGuardConfirmOnceAndCancel() {
        let (vm, box) = model()
        vm.agents = [agent(status: .completed)]
        vm.requestStop("a1")
        XCTAssertNil(vm.pendingStop)
        XCTAssertTrue(box.stops.isEmpty)

        vm.agents = [agent(id: "live", status: .running)]
        vm.requestStop("missing")
        XCTAssertNil(vm.pendingStop)

        vm.agents = [agent(id: "native", status: .running, childThreadID: nil, origin: .providerNative)]
        vm.requestStop("native")
        XCTAssertNil(vm.pendingStop)

        vm.agents = [agent(id: "live", title: "Parser", status: .running)]
        vm.requestStop("live")
        XCTAssertEqual(vm.pendingStop?.confirmation.title, "Stop agent?")
        XCTAssertEqual(vm.pendingStop?.confirmation.message, "Stop Parser?")
        XCTAssertEqual(vm.pendingStop?.confirmation.confirmLabel, "Stop")
        if case .agent(let threadID, let subagentID) = vm.pendingStop?.target {
            XCTAssertEqual(threadID, "t-parent")
            XCTAssertEqual(subagentID, "live")
        } else {
            XCTFail("expected agent stop target")
        }
        vm.confirmStop()
        XCTAssertEqual(box.stops.count, 1)
        XCTAssertNil(vm.pendingStop)
        XCTAssertTrue(vm.stoppingAgentIDs.contains("live"))
        vm.requestStop("live")
        XCTAssertNil(vm.pendingStop)
        vm.confirmStop()
        XCTAssertEqual(box.stops.count, 1)

        vm.stopFinished(agentID: "live")
        XCTAssertFalse(vm.stoppingAgentIDs.contains("live"))
        vm.requestStop("live")
        XCTAssertNotNil(vm.pendingStop)
        vm.cancelStop()
        XCTAssertNil(vm.pendingStop)
        XCTAssertEqual(box.stops.count, 1)
    }
}
