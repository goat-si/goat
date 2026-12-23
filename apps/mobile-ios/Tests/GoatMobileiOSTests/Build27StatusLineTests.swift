import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Records what a stop calls.
final class StopRecordingClient: GoatCoreClientForwarding, @unchecked Sendable {
    let inner = PreviewGoatCoreClient()
    private let lock = NSLock()
    private var stored: [String] = []
    var calls: [String] { lock.withLock { stored.sorted() } }

    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { inner }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { inner }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { lock.withLock { stored.append("interrupt \(threadID)") } }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        if case .agent(_, let id) = target { lock.withLock { stored.append("agent \(id)") } }
    }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot {
        lock.withLock { stored.append("run \(threadID)") }
        return try await inner.stopThreadRun(threadID: threadID)
    }
}

/// Build 27: goal, agents and background work in one line and its sheet (audit 4.6, 4.7).
@MainActor
final class Build27StatusLineTests: XCTestCase {
    private typealias Line = ThreadStatusLine
    private static let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")
    private let thread = GoatThreadRef(environmentId: "env-1", threadId: "parent")

    private func goal(_ status: String, tokens: UInt64? = 433_000, seconds: UInt64? = 2_160, objective: String = "Ship it") -> ThreadProviderGoalSnapshot {
        ThreadProviderGoalSnapshot(objective: objective, status: status, tokensUsed: tokens, timeUsedSeconds: seconds, checks: 2)
    }

    private func text(_ facts: Line.Facts, _ locale: Locale = en, step: Int = 0) -> String? { Line.resolve(facts, locale: locale)?.text(step: step) }

    // MARK: Words

    func testTheLineReadsAsTheOwnerApprovedIt() {
        let facts = Line.Facts(goal: goal("active"), isWorking: true, agents: .init(live: 2, total: 2), stop: .agents)
        XCTAssertEqual(text(facts, Self.ko), "목표 진행 중 · 433k · 36분 · 에이전트 2/2")
        XCTAssertEqual(text(facts), "Pursuing goal · 433k · 36m · Agents 2/2")
        XCTAssertEqual(Line.resolve(facts, locale: Self.en)?.symbol, .goal)
    }

    func testTheLineSaysTheMostImportantThingFirst() {
        let agents = Line.Agents(live: 1, total: 3), task = [Line.Task(label: "pnpm test")]
        let table: [(Line.Facts, String?)] = [
            (.init(), nil),
            (.init(goal: goal("blocked"), agents: agents, tasks: task), "Goal blocked · 433k · 36m · Agents 1/3 · Running: pnpm test"),
            (.init(goal: goal("budget_limited", seconds: nil)), "Goal reached its token budget · 433k"),
            (.init(goal: goal("paused"), agents: agents, tasks: task), "Agents 1/3 · Running: pnpm test · Goal paused"),
            (.init(goal: goal("active"), agents: agents), "Agents 1/3 · Goal set"),
            (.init(tasks: task + task), "Tasks: 2"),
            (.init(agents: .init(live: 0, total: 4)), "Agents done: 4"),
            (.init(goal: goal("complete")), nil),
            (.init(goal: goal("complete"), showsFinishedGoal: true), "Goal complete"),
            (.init(persistence: .paused), "Persistence mode: Paused"),
        ]
        for (facts, words) in table { XCTAssertEqual(text(facts), words) }
        XCTAssertEqual(Line.resolve(.init(goal: goal("blocked")), locale: Self.en)?.symbol, .attention)
    }

    func testTimeThenTokensThenNamesGiveWayAndNeverTheStateOrTheAgents() {
        let facts = Line.Facts(goal: goal("active"), isWorking: true, agents: .init(live: 1, total: 3), tasks: [.init(label: "pnpm test")])
        XCTAssertEqual((0...Line.steps).map { text(facts, step: $0) }, [
            "Pursuing goal · 433k · 36m · Agents 1/3 · Running: pnpm test", "Pursuing goal · 433k · Agents 1/3 · Running: pnpm test",
            "Pursuing goal · Agents 1/3 · Running: pnpm test", "Pursuing goal · Agents 1/3 · Tasks: 1",
        ])
    }

    func testAFinishedGoalShowsUntilTheNextMessage() {
        let goals = ThreadFinishedGoals(), done = goal("complete")
        XCTAssertFalse(goals.shows(goal("active"), thread: "t", lastMessage: "m1"))
        goals.note(done, thread: "t", lastMessage: "m1")
        XCTAssertTrue(goals.shows(done, thread: "t", lastMessage: "m1"))
        goals.note(done, thread: "t", lastMessage: "m2")
        XCTAssertFalse(goals.shows(done, thread: "t", lastMessage: "m2"))
        goals.note(goal("active"), thread: "t", lastMessage: "m2")
        goals.note(done, thread: "t", lastMessage: "m3")
        XCTAssertTrue(goals.shows(done, thread: "t", lastMessage: "m3"), "the same goal, set and reached again")
    }

    func testEveryLanguageHasItsOwnWords() {
        let facts = Line.Facts(goal: goal("active"), isWorking: true, agents: .init(live: 1, total: 3), tasks: [.init(label: "x")])
        let lines = ["en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"].compactMap { text(facts, Locale(identifier: $0)) }
        XCTAssertEqual(Set(lines).count, 9, "\(lines)")
        XCTAssertTrue(lines.allSatisfy { $0.contains("1/3") })
    }

    // MARK: Height

    private func height(_ view: some View, width: CGFloat = 393) -> CGFloat {
        let renderer = ImageRenderer(content: view.frame(width: width).environment(\.goatPalette, .light))
        return CGFloat(renderer.cgImage?.height ?? 0) / renderer.scale
    }

    func testGoalAndRunningWorkAreOneLine() async throws {
        let host = try await SlowNetHost()
        let vm = host.screen()
        await vm.load()
        host.sendCard(["goal": ["objective": String(repeating: "Ship it. ", count: 40), "status": "active", "tokensUsed": 433_000]])
        await host.client.waitForDrainIdle()
        vm.applyTurnControl()
        XCTAssertNotNil(vm.turnControl.control.goal)
        XCTAssertLessThanOrEqual(height(ThreadTurnNoticesView(viewModel: vm)), 1, "no goal card above the composer")
        let facts = Line.Facts(goal: vm.turnControl.control.goal, isWorking: true, agents: .init(live: 2, total: 2), tasks: [.init(label: "pnpm test")], stop: .choose)
        for name in ["en", "ko", "de", "ru"] {
            let line = try XCTUnwrap(Line.resolve(facts, locale: Locale(identifier: name)))
            for width in [320.0, 393] {
                XCTAssertEqual(height(ThreadStatusLineView(line: line, onOpen: {}, onStop: {}), width: width), 52, accuracy: 1, "\(name) \(width)")
            }
        }
    }

    #if canImport(UIKit)
    /// Text on a Mac does not follow the text size.
    func testTheLargestTextSizesTakeTwoLines() throws {
        let facts = Line.Facts(goal: goal("active"), isWorking: true, agents: .init(live: 2, total: 2), stop: .agents)
        let line = try XCTUnwrap(Line.resolve(facts, locale: Self.ko)), view = ThreadStatusLineView(line: line, onOpen: {}, onStop: {})
        let one = height(ThreadStatusLineView(line: try XCTUnwrap(Line.resolve(.init(goal: goal("active")), locale: Self.ko)), onOpen: {}, onStop: {})
            .environment(\.dynamicTypeSize, .accessibility3))
        XCTAssertGreaterThan(height(view.environment(\.dynamicTypeSize, .accessibility3)), one + 20, "the agents stay readable")
    }
    #endif

    // MARK: Stop

    private func agent(_ id: String, child: String?) -> AgentSnapshot {
        AgentSnapshot(
            id: id, threadID: "parent", runID: nil, title: id, prompt: "p", status: .running, progress: nil, result: nil, childThreadID: child,
            remoteHost: nil, remoteThreadID: nil, workflowName: nil, isWorkflow: false, origin: .appOwned, driver: nil, nativeTaskID: nil,
            nativeRefStrong: false, startedAt: nil, completedAt: nil, updatedAt: Date()
        )
    }

    private func model(agents: [AgentSnapshot] = [], items: [ThreadBackgroundWork.Item] = [], busy: Bool, delegates: Bool = false) -> ThreadFloatingControlModel {
        let model = ThreadFloatingControlModel(stopStore: ThreadBackgroundStopStore())
        model.receiveAgents(ThreadAgentRoster(runs: [], agents: agents, hostEnvironments: [:], metadataByAgentID: [:], workflowGroups: []), canStop: true)
        model.backgroundWork = ThreadBackgroundWork(items: items, parentBusy: busy, canOperateThread: true, delegatesChildStopToParent: delegates)
        return model
    }

    private let command = ThreadBackgroundWork.Item(taskID: "cmd", kind: .command, label: "pnpm test", description: nil, childThreadID: nil, waiting: false)
    private func child(_ id: String) -> ThreadBackgroundWork.Item {
        .init(taskID: "task-\(id)", kind: .subagent, label: id, description: nil, childThreadID: id, waiting: false)
    }

    /// Runs a stop that then waits for the work to end, and returns the calls it made.
    private func calls(_ stop: @escaping @MainActor (StopRecordingClient) async -> Void) async -> [String] {
        let client = StopRecordingClient()
        let task = Task { await stop(client) }
        await eventually("a call") { !client.calls.isEmpty }
        try? await Task.sleep(for: .milliseconds(50))  // discipline-allow: test-fixed-sleep leaves room for a call that must not come
        task.cancel()
        return client.calls
    }

    func testStopOnTheLineEndsBackgroundWorkAndNotTheTurn() async {
        // The turn runs, and this host would stop children together with their parent.
        let agents = model(agents: [agent("a", child: "c1")], items: [child("c1"), child("c2")], busy: true, delegates: true)
        XCTAssertEqual(agents.statusStop, .agents)
        let made = await calls { [thread] in await agents.stopAgents(thread: thread, client: $0) }
        XCTAssertEqual(made, ["agent a", "interrupt c2"], "each agent once, and never the parent")

        let tasks = model(items: [command], busy: false)
        XCTAssertEqual(tasks.statusStop, .tasks)
        let ended = await calls { [thread] in await tasks.stopTasks(thread: thread, client: $0) }
        XCTAssertEqual(ended, ["interrupt parent"], "the turn is over; the host ends its tasks this way")
    }

    func testTasksOfARunningTurnHaveNoStopOnTheLine() async {
        let busy = model(items: [command], busy: true)
        XCTAssertNil(busy.statusStop)
        let client = StopRecordingClient()
        await model(items: [command], busy: false).stopTasks(thread: thread, client: client, turnRuns: true)
        XCTAssertEqual(client.calls, [], "a turn began and the list of background work does not know yet")
        await busy.stopTasks(thread: thread, client: client)
        XCTAssertEqual(client.calls, [])
    }

    func testWithAgentsAndTasksStopOpensTheSheet() {
        XCTAssertEqual(model(agents: [agent("a", child: "c1")], items: [command], busy: false).statusStop, .choose)
        XCTAssertEqual(model(agents: [agent("a", child: "c1")], items: [command], busy: true).statusStop, .choose)
        let watcher = model(agents: [agent("a", child: "c1")], busy: false)
        watcher.receiveAgents(watcher.roster, canStop: false)
        XCTAssertNil(watcher.statusStop, "nothing to stop without the right to")
    }

    // MARK: Clear

    func testClearingAGoalAsksFirst() async throws {
        let host = try await SlowNetHost()
        let log = PagedLog([SlowNetHost.message(1, user: true)])
        host.bridge.inner.rpcStructuredResponder = { log.answer($0, $1) }
        let vm = host.screen()
        await vm.load()
        host.sendCard(["goal": ["objective": "Ship it", "status": "active"]])
        await host.client.waitForDrainIdle()
        vm.applyTurnControl()
        let controls = ThreadGoalControls(viewModel: vm)
        func sent() -> [String] {
            host.bridge.inner.recordedRPCs.filter { $0.method == "goal_control" }.compactMap {
                LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON)?["action"] as? String
            }
        }
        controls.askToClear()
        XCTAssertTrue(controls.asksToClear)
        XCTAssertEqual(sent(), [], "nothing happens before the answer")
        await controls.clear()
        XCTAssertFalse(controls.asksToClear)
        XCTAssertEqual(sent(), ["clear"])
    }
}
