import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadAgentsTests: XCTestCase {
    func testEmptyAndFailureAreDistinctAndRetryReturnsToLoading() {
        let model = ThreadAgentsViewModel(environmentID: "env", threadID: "thread", client: PreviewGoatCoreClient())
        model.receive(.init(runs: [], agents: [], hostEnvironments: [:], metadataByAgentID: [:], workflowGroups: []))
        XCTAssertEqual(model.state, .empty)
        model.receiveFailure("Disconnected")
        XCTAssertEqual(model.state, .failed("Disconnected"))
        model.prepareRetry()
        XCTAssertEqual(model.state, .loading)
    }
}

extension ThreadAgentsTests {
    private func agent(status: AgentStatus = .running, host: String? = nil) -> AgentSnapshot {
        AgentSnapshot(id: "agent", threadID: "parent", runID: "run", title: "Search", prompt: "Search sources",
            status: status, progress: "Reading", result: "Finished", childThreadID: "child", remoteHost: host,
            remoteThreadID: host == nil ? nil : "remote-child", workflowName: nil, isWorkflow: false,
            origin: .appOwned, driver: nil, nativeTaskID: nil, nativeRefStrong: false,
            startedAt: Date(timeIntervalSince1970: 1), completedAt: status.isTerminal ? Date(timeIntervalSince1970: 3) : nil,
            updatedAt: Date(timeIntervalSince1970: 3))
    }

    func testRowResolutionAndStopEligibility() {
        let live = agent(host: "studio")
        let row = resolveAgentSheetRow(live, environmentID: "local", resolveHost: { $0 == "studio" ? "remote" : nil }, nowMs: 4000, metadata: "Model")
        XCTAssertEqual(row.openTarget, AgentOpenTarget(environmentID: "remote", threadID: "remote-child"))
        XCTAssertEqual(row.metadata, "Model")
        XCTAssertEqual(row.model.statusLabel, "Working")
        XCTAssertEqual(row.stop, .agent(threadID: "parent", subagentID: "agent"))
        XCTAssertNil(resolveAgentStopTarget(agent(status: .completed)))
        XCTAssertNil(resolveAgentOpenTarget(live, environmentID: "local", resolveHost: { _ in nil }))
    }

    func testPermissionHidesStop() {
        let model = ThreadAgentsViewModel(environmentID: "env", threadID: "thread", client: PreviewGoatCoreClient())
        let target = resolveAgentStopTarget(agent())!
        XCTAssertFalse(model.canStop(target))
        model.stopPermission = true
        XCTAssertTrue(model.canStop(target))
        model.stoppingAgentIDs.insert("agent")
        XCTAssertFalse(model.canStop(target))
    }
}

private actor ThreadAgentsStopGate {
    private var ready = false
    private var readyWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?

    func block() async {
        ready = true
        readyWaiter?.resume()
        readyWaiter = nil
        await withCheckedContinuation { releaseWaiter = $0 }
    }
    func waitUntilReady() async {
        if ready { return }
        await withCheckedContinuation { readyWaiter = $0 }
    }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
}

extension ThreadAgentsTests {
    func testStopPermissionPendingAndFailure() async {
        let gate = ThreadAgentsStopGate()
        let model = ThreadAgentsViewModel(environmentID: "env", threadID: "thread", client: PreviewGoatCoreClient()) { _, _ in
            await gate.block()
            throw GoatCoreError.rpcFailure(message: "Host refused")
        }
        let target = AgentStopTarget.agent(threadID: "parent", subagentID: "agent")
        await model.stop(target)
        XCTAssertTrue(model.stoppingAgentIDs.isEmpty)
        model.stopPermission = true
        let task = Task { await model.stop(target) }
        await gate.waitUntilReady()
        XCTAssertTrue(model.stoppingAgentIDs.contains("agent"))
        XCTAssertFalse(model.canStop(target))
        await gate.release()
        await task.value
        XCTAssertTrue(model.stoppingAgentIDs.isEmpty)
        XCTAssertEqual(model.stopFailure, "Host refused")
    }
}

extension ThreadAgentsTests {
    func testSubscriptionFailureDoesNotBecomeEmpty() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .rpcFailure(message: "Disconnected")
        let model = ThreadAgentsViewModel(environmentID: "env", threadID: "thread", client: client)
        await model.listen()
        XCTAssertEqual(model.state, .failed("Disconnected"))
        model.prepareRetry()
        XCTAssertEqual(model.state, .loading)
    }
}

extension ThreadAgentsTests {
    func testPreviewStreamsWorkflowAndRemoteRoster() async throws {
        let client = PreviewGoatCoreClient()
        var received: ThreadAgentRoster?
        for try await roster in client.subscribeThreadAgents(environmentID: "env", threadID: "parent") {
            received = roster
            break
        }
        let roster = try XCTUnwrap(received)
        XCTAssertTrue(roster.agents.contains { $0.status == .running })
        XCTAssertTrue(roster.agents.contains { $0.status == .completed })
        XCTAssertTrue(roster.agents.contains { $0.status == .failed })
        XCTAssertEqual(roster.workflowGroups.count, 1)
        let remote = try XCTUnwrap(roster.agents.first { $0.remoteHost != nil })
        let hostMap = roster.hostEnvironments
        XCTAssertEqual(resolveAgentOpenTarget(remote, environmentID: "env", resolveHost: { hostMap[$0] })?.environmentID, "macbookpro2")
    }
}

extension ThreadAgentsTests {
    func testWorkflowStopRequiresRunningClaudeNativeTask() {
        var workflow = agent()
        workflow.isWorkflow = true
        workflow.origin = .providerNative
        workflow.driver = "claudeAgent"
        workflow.nativeTaskID = "task"
        XCTAssertEqual(resolveAgentStopTarget(workflow), .workflow(threadID: "parent", subagentID: "agent"))
        workflow.status = .waiting
        XCTAssertNil(resolveAgentStopTarget(workflow))
        workflow.status = .running
        workflow.nativeTaskID = nil
        XCTAssertNil(resolveAgentStopTarget(workflow))
    }
}

extension ThreadAgentsTests {
    func testWorkflowSelectionPrefersActiveThenToggles() {
        let phases: [ThreadAgentWorkflowPhase] = [
            .init(id: "done", title: "Done", members: [agent(status: .completed)]),
            .init(id: "active", title: "Active", members: [agent(status: .running)]),
            .init(id: "failed", title: "Failed", members: [agent(status: .failed)]),
        ]
        XCTAssertEqual(nextThreadAgentPhase(phases, selected: nil), "active")
        XCTAssertNil(nextThreadAgentPhase(phases, selected: "active"))
        XCTAssertEqual(nextThreadAgentPhase(phases, selected: "active", tapped: "failed"), "failed")
        XCTAssertNil(nextThreadAgentPhase(phases, selected: "failed", tapped: "failed"))
    }

    func testWorkflowSelectionSkipsQueuedPhaseWhenAnotherIsWorking() {
        let phases: [ThreadAgentWorkflowPhase] = [
            .init(id: "queued", title: "Queued", members: [agent(status: .pending)]),
            .init(id: "working", title: "Working", members: [agent(status: .running)]),
        ]
        XCTAssertEqual(nextThreadAgentPhase(phases, selected: nil), "working")
        XCTAssertEqual(threadAgentPhaseLabel(phases[0]), "Queued")
        XCTAssertEqual(threadAgentPhaseAccessibilityLabel(phases[0]), "Queued phase, Queued")
        XCTAssertEqual(threadAgentPhaseLabel(phases[1]), "0/1 Working")
        XCTAssertEqual(threadAgentPhaseAccessibilityLabel(phases[1]), "Working phase, Working, 0/1 completed")
    }
}
