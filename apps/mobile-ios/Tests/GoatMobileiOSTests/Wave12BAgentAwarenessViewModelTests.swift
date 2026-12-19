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

    func testDismissedTriggerStaysUntilKindOrStartChanges() {
        let (vm, _) = model()
        vm.updateDraft("@files", cursorUTF16: Array("@files".utf16).count)
        XCTAssertEqual(vm.trigger?.kind, .path)
        XCTAssertEqual(vm.trigger?.rangeStart, 0)
        vm.dismissTrigger()
        XCTAssertNil(vm.trigger)
        XCTAssertEqual(vm.dismissedTriggerStart, 0)

        vm.updateDraft("x @files", cursorUTF16: Array("x @files".utf16).count)
        XCTAssertEqual(vm.trigger?.kind, .path)
        XCTAssertEqual(vm.trigger?.rangeStart, 2)

        vm.updateDraft("/model", cursorUTF16: Array("/model".utf16).count)
        XCTAssertEqual(vm.trigger?.kind, .slashCommand)
        vm.dismissTrigger()
        XCTAssertNil(vm.trigger)
        vm.updateDraft("$deploy", cursorUTF16: Array("$deploy".utf16).count)
        XCTAssertEqual(vm.trigger?.kind, .skill)
        XCTAssertEqual(vm.trigger?.query, "deploy")
    }

    func testSelectAppliesActionAndLaunchPage() {
        let (vm, box) = model()
        vm.updateDraft("/model ", cursorUTF16: Array("/model".utf16).count)
        let clear = ComposerTriggerRow(
            id: "cmd:model",
            section: nil,
            title: "/model",
            subtitle: "Switch model",
            symbol: "terminal",
            action: .clearToken(command: "model")
        )
        vm.dismissTrigger()
        vm.select(clear)
        XCTAssertEqual(vm.draftText, "/model ")
        XCTAssertNil(vm.lastCommand)

        vm.updateDraft("/model ", cursorUTF16: Array("/model".utf16).count)
        XCTAssertNil(vm.trigger)
        vm.updateDraft("go /model", cursorUTF16: Array("go /model".utf16).count)
        vm.select(clear)
        XCTAssertEqual(vm.draftText, "go ")
        XCTAssertEqual(vm.lastCommand, "model")
        XCTAssertEqual(vm.cursorUTF16, 3)

        vm.updateDraft("@", cursorUTF16: 1)
        vm.select(
            ComposerTriggerRow(
                id: "category:skill",
                section: "Categories",
                title: "Skills",
                subtitle: "Browse available skills",
                symbol: "star",
                action: .insertPrefix("@skill:")
            )
        )
        XCTAssertEqual(vm.draftText, "@skill:")
        XCTAssertNil(vm.lastCommand)

        let children = Array(0..<30)
        vm.toggleLaunchGroup("group")
        var layout = vm.launchLayout(for: "group", children: children, routeIndex: 27)
        XCTAssertEqual(layout.shown.count, 26)
        XCTAssertEqual(layout.shown.last, 27)
        XCTAssertEqual(layout.hiddenCount, 4)

        vm.showMore("group")
        layout = vm.launchLayout(for: "group", children: children, routeIndex: 27)
        XCTAssertEqual(layout.shown.count, 30)
        XCTAssertEqual(layout.hiddenCount, 0)

        vm.toggleLaunchGroup("group")
        layout = vm.launchLayout(for: "group", children: children, routeIndex: 27)
        XCTAssertEqual(layout.shown.count, 0)
        XCTAssertEqual(layout.hiddenCount, 0)
        XCTAssertNil(vm.launchLimits["group"])

        vm.toggleLaunchGroup("group")
        vm.launchLimits["group"] = 5
        layout = vm.launchLayout(for: "group", children: children, routeIndex: 7)
        XCTAssertEqual(layout.shown, [0, 1, 2, 3, 4, 7])
        XCTAssertEqual(layout.hiddenCount, 24)

        vm.agents = [agent(id: "live", status: .running)]
        vm.metadataByID["live"] = "Codex · gpt · high"
        vm.nowMs = 5_000
        vm.openAgents()
        XCTAssertTrue(vm.agentsSheetPresented)
        XCTAssertEqual(vm.sheetRows.first?.openHint, "Opens this agent's thread")
        XCTAssertEqual(vm.sheetRows.first?.openTarget?.threadID, "child-1")
        XCTAssertEqual(vm.sheetRows.first?.metadata, "Codex · gpt · high")
        XCTAssertNotNil(vm.sheetRows.first?.stop)
        vm.jumpToThread("live")
        XCTAssertEqual(box.opens.count, 1)
        XCTAssertEqual(box.opens.first?.environmentID, "env")
        XCTAssertEqual(box.opens.first?.threadID, "child-1")
        XCTAssertFalse(vm.agentsSheetPresented)

        vm.agents = [agent(id: "remote", status: .failed, childThreadID: nil, remoteHost: "pen", remoteThreadID: nil, origin: .providerNative)]
        vm.agentsSheetPresented = true
        XCTAssertEqual(
            vm.sheetRows.first?.openHint,
            "Runs on pen. Connect to it to open this agent's thread."
        )
        XCTAssertNil(vm.sheetRows.first?.openTarget)
        vm.jumpToThread("remote")
        XCTAssertEqual(box.opens.count, 1)
        XCTAssertTrue(vm.agentsSheetPresented)

        vm.agents = [agent(id: "remote", status: .running, childThreadID: nil, remoteHost: "pen", remoteThreadID: "rt", origin: .providerNative)]
        vm.jumpToThread("remote")
        XCTAssertEqual(box.opens.last?.environmentID, "env-pen")
        XCTAssertEqual(box.opens.last?.threadID, "rt")
        XCTAssertFalse(vm.agentsSheetPresented)
    }
}
