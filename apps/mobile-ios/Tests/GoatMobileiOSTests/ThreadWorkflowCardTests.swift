import SwiftUI
import XCTest
#if canImport(GoatClientCore)
import GoatClientCore
#endif
@testable import GoatMobileiOSCore

enum WorkflowFixtures {
    static func agent(_ index: UInt32, _ label: String, _ state: FfiWorkflowAgentState, error: String? = nil, tool: String? = nil) -> FfiWorkflowAgent {
        FfiWorkflowAgent(
            index: index, label: label, state: state, agentId: state == .queued ? nil : "agent-\(index)", phaseIndex: 1, model: "opus",
            error: error, lastToolName: tool == nil ? nil : "Read", lastToolSummary: tool, tokens: 48_200, toolCalls: 12, durationMs: 94_000
        )
    }

    static func phase(_ position: UInt32, _ title: String, _ state: FfiWorkflowPhaseState, done: UInt32, failed: UInt32 = 0, total: UInt32) -> FfiWorkflowPhase {
        FfiWorkflowPhase(
            index: position - 1, position: position, count: 3, title: title, detail: nil, state: state,
            done: done, failed: failed, running: 0, queued: 0, total: total
        )
    }

    static func run(_ status: FfiWorkflowRunStatus = .running, korean: Bool = false) -> FfiWorkflowRunView {
        let isActive = status == .running
        let phases = [
            phase(1, korean ? "변경 범위 조사" : "Map the change", .completed, done: 4, total: 4),
            phase(2, korean ? "모바일 화면과 접근성 문구를 함께 검토" : "Review each area", .running, done: 2, failed: 1, total: 7),
            phase(3, korean ? "결과 정리" : "Summarize", .waiting, done: 0, total: 1),
        ]
        let why = korean ? "테스트 실행이 제한 시간 안에 끝나지 않았어요" : "Tests did not finish in time"
        return FfiWorkflowRunView(
            taskId: "task-1", runId: "wf-1", name: korean ? "릴리스 전 전체 코드 검토" : "Release review", status: status, isActive: isActive,
            currentPhase: phases[1], phases: phases,
            counts: FfiWorkflowAgentCounts(total: 12, queued: 2, running: 2, completed: 6, failed: 1), autoOpen: isActive || status == .failed,
            visibleAgents: [
                agent(5, korean ? "안드로이드 화면 검토" : "Review Android", .failed, error: why),
                agent(4, korean ? "아이폰 화면과 다크 모드 대비 검토" : "Review iOS", .running, tool: "ThreadFeedRowView.swift"),
                agent(6, korean ? "보안 검토" : "Review security", .running, tool: "phone_policy.rs"),
                agent(7, korean ? "문서 검토" : "Review docs", .queued),
                agent(8, korean ? "번역 검토" : "Review copy", .queued),
            ],
            moreAgents: [agent(0, korean ? "호스트 조사" : "Map the host", .completed), agent(1, korean ? "웹 조사" : "Map the web app", .stopped)],
            hiddenCount: 7, failureCount: 1,
            inlineFailures: [FfiWorkflowFailure(index: 5, label: korean ? "안드로이드 화면 검토" : "Review Android", message: why)],
            stopTarget: isActive ? FfiNativeStopTarget(targetJson: "{}", subagentId: "task-1", expectedRunId: "run-1") : nil,
            canResume: false, resumableRunId: nil, usageLimitResetsAt: nil, interruptionReason: nil,
            totalTokens: 412_000, toolCalls: 96, durationMs: 240_000, lastToolName: nil, lastToolSummary: nil
        )
    }

    static func live(_ id: String, _ run: FfiWorkflowRunView? = nil) -> FfiLiveWork {
        FfiLiveWork(
            taskId: id, isWorkflow: run != nil, isPending: false, itemId: nil, parentTaskId: nil, title: "Look up the schema", progress: nil,
            lastToolName: "Read", lastToolSummary: "schema.sql", tokens: nil, toolCalls: nil, durationMs: nil,
            startedAt: "2026-12-27T10:00:00Z", stopTarget: nil, workflow: run
        )
    }
}

@MainActor
final class ThreadWorkflowCardTests: XCTestCase, ThreadFeedEvidenceRendering {
    private let english = Locale(identifier: "en"), korean = Locale(identifier: "ko")

    func testTheCardFollowsTheRunUntilAPersonChooses() {
        var choice = ThreadWorkflowCardChoice()
        XCTAssertTrue(choice.isOpen(WorkflowFixtures.run(.running)))
        XCTAssertFalse(choice.isOpen(WorkflowFixtures.run(.completed)))
        XCTAssertTrue(choice.isOpen(WorkflowFixtures.run(.failed)))
        choice.isOpen = false
        XCTAssertFalse(choice.isOpen(WorkflowFixtures.run(.running)))
    }

    func testAStoppedAgentIsNeutralAndNobodyWorksInAnEndedRun() {
        let stopped = ThreadWorkflowCopy.mark(.stopped, runIsActive: true, english)
        XCTAssertEqual(stopped.tone, .neutral)
        XCTAssertNotEqual(stopped, ThreadWorkflowCopy.mark(.failed, runIsActive: true, english))
        XCTAssertEqual(ThreadWorkflowCopy.mark(.running, runIsActive: false, english), stopped)
        XCTAssertEqual(ThreadWorkflowCopy.mark(.queued, runIsActive: false, english), stopped)
    }

    func testEveryStateHasItsOwnShapeAndWord() {
        let marks = [FfiWorkflowRunStatus.queued, .running, .completed, .failed, .interrupted, .cancelled, .unknown]
            .map { ThreadWorkflowCopy.mark($0, english) }
        XCTAssertEqual(Set(marks.map(\.symbol)).count, marks.count)
        XCTAssertEqual(Set(marks.map(\.label)).count, marks.count)
    }

    func testThePhaseStripSharesTheWidthByAgents() {
        let widths = ThreadWorkflowPhaseStrip.widths([4, 8, 0], in: 134)
        XCTAssertEqual(widths, [40, 80, 10])
        XCTAssertEqual(ThreadWorkflowPhaseStrip.widths([], in: 100), [])
    }

    func testTheLiveRunReplacesTheRecordedOneAndItsAgentsDrawOnce() {
        var recorded = ThreadFeedSubagent(id: "task-1", title: "Review", status: .running)
        recorded.workflow = WorkflowFixtures.run(.interrupted)
        let model = ThreadSubagentGroupModel(id: "row", subagents: [
            recorded, ThreadFeedSubagent(id: "agent-4", title: "Review iOS", status: .running),
            ThreadFeedSubagent(id: "other", title: "Other", status: .running),
        ])
        let live = ThreadLiveWork(items: [WorkflowFixtures.live("task-1", WorkflowFixtures.run(.running))])
        let parts = ThreadWorkflowRowParts(model, work: live)
        XCTAssertEqual(parts.runs.map(\.status), [.running])
        XCTAssertEqual(parts.agents.subagents.map(\.id), ["other"])
        XCTAssertEqual(ThreadWorkflowRowParts(model, work: ThreadLiveWork()).runs.map(\.status), [.interrupted])
    }

    func testOnlyWorkTheFeedDoesNotShowGetsARowBelow() {
        let work = ThreadLiveWork(items: [
            WorkflowFixtures.live("task-1", WorkflowFixtures.run()), WorkflowFixtures.live("agent-4"), WorkflowFixtures.live("shown"), WorkflowFixtures.live("new"),
        ])
        XCTAssertEqual(work.unshown(["shown"]).map(\.taskId), ["task-1", "new"])
        XCTAssertEqual(work.unshown(["shown", "task-1"]).map(\.taskId), ["new"])
    }

    func testSiblingsKeepTheirStartOrder() {
        XCTAssertEqual(WorkflowAgentTranscriptSheet.siblings(WorkflowFixtures.run()).map(\.index), [0, 1, 4, 5, 6, 7, 8])
    }

    /// The app hands its screens a client inside wrappers, so Stop has to find the live one.
    func testStopReachesTheHostThroughTheClientTheAppMakes() async throws {
        let (bootstrap, client, _, _, bridge, folder) = try await LiveTF2UnwiredSweepTests.makeBootstrappedLiveStack()
        defer { _ = bootstrap; try? FileManager.default.removeItem(at: folder) }
        bridge.rpcResponder = { _, _ in (true, #"{"stopAgents":[]}"#, nil) }
        let model = ThreadDetailViewModel(
            threadID: LiveTF2UnwiredSweepTests.threadID, machineID: LiveTF2UnwiredSweepTests.envID, client: client
        )
        let target = FfiNativeStopTarget(targetJson: #"{"kind":"native","subagentId":"task-1"}"#, subagentId: "task-1", expectedRunId: "run-1")
        XCTAssertNil(model.stopAction(nil))
        let stop = try XCTUnwrap(model.stopAction(target), "The row shows no Stop")
        try await stop()
        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "stop_agents" })
        let targets = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)?["targets"] as? [[String: Any]]
        XCTAssertEqual(targets?.compactMap { $0["subagentId"] as? String }, ["task-1"])
    }

    func testAWorkingAgentIsLookedForUntilItsItemArrives() async {
        var asked = 0
        weak var follower: ThreadSubagentTranscriptModel?
        let model = ThreadSubagentTranscriptModel(title: "Review", modelLabel: nil, pollInterval: .milliseconds(1)) {
            asked += 1
            if asked < 4 { throw ThreadSubagentNotRecordedYet() }
            XCTAssertEqual(follower?.isAwaited, true, "The sheet says that nothing is recorded yet")
            return #"{"turnItem":{"type":"subagent","status":"completed","prompt":"Look","result":"Done"}}"#
        }
        follower = model
        await model.follow()
        XCTAssertEqual(asked, 4)
        XCTAssertFalse(model.isAwaited)
        guard case .loaded(let transcript) = model.state else { return XCTFail("\(model.state)") }
        XCTAssertEqual(transcript.result, "Done")
    }

    func testTheWordsOfTheCardInKorean() {
        XCTAssertEqual(ThreadWorkflowCopy.stopAll(12, "Review", korean), "에이전트 12개 작업을 중지할까요?")
        XCTAssertEqual(ThreadWorkflowCopy.stopAll(12, "Review", english), "Stop the work of all agents (12)?")
        XCTAssertEqual(ThreadWorkflowCopy.stopAll(0, "Review", english), "Stop Review")
        XCTAssertEqual(ThreadWorkflowCopy.mark(.cancelled, korean).label, "중지됨")
        XCTAssertEqual(ThreadWorkflowCopy.agent(4, 7, korean), "목록 7개 중 4번째")
        XCTAssertEqual(ThreadWorkLogText.formatDuration(milliseconds: 94_000, locale: korean), "1분 34초")
    }

    func testTheTasksTheHostLeftOutAreCounted() {
        XCTAssertEqual(ThreadWorkflowCopy.otherTasks(3, english), "Other running tasks: 3")
        XCTAssertEqual(ThreadWorkflowCopy.otherTasks(3, korean), "그 밖에 실행 중인 작업 3개")
        XCTAssertFalse(ThreadLiveWork(items: [], hiddenCount: 1).isEmpty)
    }

    // MARK: - Turns started by background work, and requests without a run

    private let wake: [String: Any] = [
        "type": "input.accepted", "seq": 1, "inputId": "in-1", "author": "system", "text": "[task task-1 finished]", "at": "2026-12-27T10:00:00Z",
        "trigger": ["taskId": "task-1", "workflowName": "Release review", "status": "completed", "completedAgents": 11, "failedAgents": 1],
    ]

    func testAWakeTurnCarriesItsTriggerInTheFeedAndTheMessages() throws {
        let json = LiveGoatCoreClientProjections.encodeJSON(["threadId": "t", "lines": [wake]])
        let messages = LiveGoatCoreClientProjections.projectThreadPage(json: json, activeMarkdownOverride: nil).messages
        XCTAssertEqual(messages.compactMap(\.wake).count, 1)
        for known in [messages, []] {
            let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(json: json, messages: known, isStreamingActive: false))
            let wakes = feed.entries.compactMap { if case .message(let message) = $0 { message.item.wake } else { nil } }
            XCTAssertEqual(wakes.map { $0.label(english) }, ["Continued after Release review\u{00A0}· Completed\u{00A0}· 1 failed"])
        }
        XCTAssertEqual(messages.first?.wake?.label(korean), "Release review 후 이어서 진행\u{00A0}· 완료\u{00A0}· 1개 실패")
    }

    func testAnInputOfAPersonHasNoTrigger() {
        var line = wake
        line["trigger"] = nil
        XCTAssertNil(ThreadWakeTrigger(line: line))
    }

    /// Background work asks without a run, and the request carries its own item.
    func testARequestWithoutARunShowsItsCard() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let fixture = root.appendingPathComponent("crates/goat2-contracts/tests/fixtures/log_line/request_opened_runless_item.json")
        let question = try String(contentsOf: fixture, encoding: .utf8)
        let approval = #"""
        {"type":"request.opened","seq":2,"requestId":"req-2","runId":null,"itemId":null,"kind":"approval","summary":"Run npm test",
         "at":"2026-12-27T10:00:01Z","item":{"id":"ap-2","type":"approval_request","requestId":"req-2","runId":null,"status":"pending",
         "requestKind":"command","prompt":"npm test","threadId":"t"}}
        """#
        let messages = LiveGoatCoreClientProjections.projectThreadPage(
            json: #"{"threadId":"t","lines":[\#(question),\#(approval)]}"#, activeMarkdownOverride: nil
        ).messages
        XCTAssertEqual(messages.compactMap(\.askRequest).count, 1)
        XCTAssertEqual(messages.compactMap(\.inlineApproval).count, 1)
    }

    // MARK: - Evidence

    private func card(_ run: FfiWorkflowRunView, showsAll: Bool = false) -> some View {
        ThreadWorkflowCardView(
            run: run, choice: .constant(ThreadWorkflowCardChoice(showsAll: showsAll)), onStop: run.stopTarget == nil ? nil : {}, onOpenAgent: { _ in }
        )
    }

    func testWriteEvidence() throws {
        for (locale, suffix) in [(english, "en"), (korean, "ko")] {
            let isKorean = suffix == "ko"
            let trigger = try XCTUnwrap(ThreadWakeTrigger(line: wake))
            let run = WorkflowFixtures.run(.running, korean: isKorean)
            let thread = ThreadDetailViewModel(threadID: "t", client: PreviewGoatCoreClient())
            try write("workflow-card-\(suffix)") {
                VStack(alignment: .leading, spacing: 12) {
                    self.card(run)
                    self.card(WorkflowFixtures.run(.completed, korean: isKorean))
                    ThreadLiveTaskRow(task: WorkflowFixtures.live("task-2"), onStop: {})
                    ThreadLiveWorkSection(work: ThreadLiveWork(hiddenCount: 3), shownIDs: [], viewModel: thread)
                    ThreadWakeDividerView(trigger: trigger)
                }
                .padding(16).environment(\.locale, locale)
            }
            try write("workflow-sheet-\(suffix)") {
                VStack(alignment: .leading, spacing: 16) {
                    WorkflowAgentFacts(agent: run.visibleAgents[0], run: run).padding([.horizontal, .top], 20)
                    WorkflowAgentSwitcher(agents: WorkflowAgentTranscriptSheet.siblings(run), runIsActive: true, place: 3) { _ in }
                }
                .environment(\.locale, locale)
            }
            try write("workflow-agent-\(suffix)") {
                VStack(alignment: .leading, spacing: 16) {
                    self.card(run, showsAll: true)
                    WorkflowAgentFacts(agent: run.visibleAgents[0], run: run)
                }
                .padding(16).environment(\.locale, locale)
            }
        }
    }
}
