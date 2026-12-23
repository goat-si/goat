import Foundation
import XCTest

@testable import GoatMobileiOSCore

final class Wave12BAgentAwarenessTests: XCTestCase {
    func ms(_ value: Double) -> Date { Date(timeIntervalSince1970: value / 1000) }
    func nl() -> String { String(UnicodeScalar(10)) }
    func tick() -> String { String(UnicodeScalar(96)) }
    func slashMark() -> String { String(UnicodeScalar(92)) }
    func quote() -> String { String(UnicodeScalar(34)) }
    func fence() -> String { tick() + tick() + tick() }
    func units(_ text: String) -> Int { Array(text.utf16).count }
    func q(_ inner: String) -> String { quote() + inner + quote() }

    func makeRun(_ id: String, _ status: AgentRunStatus, _ ordinal: Int, started: Double? = 1) -> AgentRun {
        let startedAt: Date? = started.map { self.ms($0) }
        return AgentRun(id: id, status: status, ordinal: ordinal, startedAt: startedAt)
    }

    func agent(
        id: String = "a1", threadID: String = "t-parent", runID: String? = "run-1", title: String? = "Title",
        prompt: String = "prompt", status: AgentStatus = .running, progress: String? = nil, result: String? = nil,
        childThreadID: String? = "child-1", remoteHost: String? = nil, remoteThreadID: String? = nil,
        workflowName: String? = nil, isWorkflow: Bool = false, origin: AgentOrigin = .appOwned, driver: String? = nil,
        nativeTaskID: String? = nil, nativeRefStrong: Bool = false, startedAt: Date? = Date(timeIntervalSince1970: 1), completedAt: Date? = nil,
        updatedAt: Date? = nil
    ) -> AgentSnapshot {
        AgentSnapshot(
            id: id, threadID: threadID, runID: runID, title: title, prompt: prompt, status: status, progress: progress,
            result: result, childThreadID: childThreadID, remoteHost: remoteHost, remoteThreadID: remoteThreadID,
            workflowName: workflowName, isWorkflow: isWorkflow, origin: origin, driver: driver, nativeTaskID: nativeTaskID,
            nativeRefStrong: nativeRefStrong, startedAt: startedAt, completedAt: completedAt,
            updatedAt: updatedAt ?? ms(2_000)
        )
    }

    func cand(_ id: String, _ kind: ComposerTriggerRowKind, _ title: String, subtitle: String? = nil, aliases: [String] = [], action: ComposerTriggerAction? = nil) -> ComposerTriggerCandidate {
        ComposerTriggerCandidate(id: id, kind: kind, title: title, subtitle: subtitle, symbol: "circle", aliases: aliases, action: action ?? .insert(title))
    }
    func slashCommand(_ name: String, id: String? = nil) -> ComposerTriggerCandidate { cand(id ?? "cmd:" + name, .slashCommand, name) }
    func skillNamed(_ name: String) -> ComposerTriggerCandidate { cand("skill:" + name, .skill, name) }
    func trigger(_ kind: ComposerTriggerKind, _ query: String) -> ComposerTrigger {
        ComposerTrigger(kind: kind, query: query, rangeStart: 0, rangeEnd: units(query) + 1)
    }
    func detected(_ text: String, _ cursor: Int, file: StaticString = #filePath, line: UInt = #line) -> ComposerTrigger {
        let value = detectComposerTrigger(text: text, cursorUTF16: cursor)
        XCTAssertNotNil(value, file: file, line: line)
        return value ?? ComposerTrigger(kind: .path, query: "", rangeStart: -1, rangeEnd: -1)
    }
    func assertScore(_ query: String, _ primary: String, _ expected: Double, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(scoreTriggerCandidate(query: query, primary: primary) ?? -1.0, expected, accuracy: 0.000_000_1, file: file, line: line)
    }

    func testStatusFlagsLabelsAndTones() {
        let rows: [(AgentStatus, String, AgentRowTone, Bool, Bool)] = [
            (.pending, "Working", .working, true, false),
            (.running, "Working", .working, true, false),
            (.waiting, "Waiting", .working, true, false),
            (.idle, "Idle", .stopped, false, false),
            (.completed, "Completed", .completed, false, true),
            (.failed, "Failed", .failed, false, true),
            (.cancelled, "Cancelled", .stopped, false, true),
            (.interrupted, "Interrupted", .stopped, false, true),
        ]
        XCTAssertEqual(AgentStatus.allCases.count, 8)
        for item in rows {
            let row = resolveAgentRow(agent(title: "T", status: item.0))
            XCTAssertEqual(row.statusLabel, item.1)
            XCTAssertEqual(row.tone, item.2)
            XCTAssertEqual(row.live, item.3)
            XCTAssertEqual(item.0.isActive, item.3)
            XCTAssertEqual(item.0.isTerminal, item.4)
        }
        XCTAssertTrue(AgentRunStatus.preparing.isActive)
        XCTAssertTrue(AgentRunStatus.starting.isActive)
        XCTAssertTrue(AgentRunStatus.running.isActive)
        XCTAssertTrue(AgentRunStatus.waiting.isActive)
        XCTAssertFalse(AgentRunStatus.completed.isActive)
        XCTAssertFalse(AgentRunStatus.failed.isActive)
        XCTAssertFalse(AgentRunStatus.cancelled.isActive)
        XCTAssertFalse(AgentRunStatus.interrupted.isActive)
        XCTAssertFalse(AgentRunStatus.rolledBack.isActive)
        XCTAssertEqual(AgentRunStatus.rolledBack.rawValue, "rolled_back")
        XCTAssertEqual(AgentOrigin.appOwned.rawValue, "app_owned")
        XCTAssertEqual(AgentOrigin.providerNative.rawValue, "provider_native")
    }

    func testPillFractionsPluralsIdleAndNilCases() {
        let one = deriveAgentTurnRoster(runs: [makeRun("r", .running, 1)], agents: [agent(id: "only", runID: "r", status: .running)])
        let onePill = resolveAgentPillSegment(one)
        XCTAssertEqual(onePill?.label ?? "", "1/1")
        XCTAssertEqual(onePill?.accessibilityLabel ?? "", "1 of 1 agent working")

        let four = deriveAgentTurnRoster(runs: [makeRun("r", .running, 1)], agents: [
            agent(id: "a", runID: "r", status: .running, startedAt: ms(1)),
            agent(id: "b", runID: "r", status: .running, startedAt: ms(2)),
            agent(id: "c", runID: "r", status: .completed, startedAt: ms(3)),
            agent(id: "d", runID: "r", status: .failed, startedAt: ms(4)),
        ])
        XCTAssertEqual(four?.liveCount ?? -1, 2)
        XCTAssertEqual(four?.settledCount ?? -1, 2)
        XCTAssertEqual(resolveAgentPillSegment(four)?.label ?? "", "2/4")
        XCTAssertEqual(resolveAgentPillSegment(four)?.accessibilityLabel ?? "", "2 of 4 agents working")

        let half = deriveAgentTurnRoster(runs: [makeRun("r", .running, 1)], agents: [
            agent(id: "live", runID: "r", status: .running),
            agent(id: "done", runID: "r", status: .completed),
        ])
        XCTAssertEqual(resolveAgentPillSegment(half)?.label ?? "", "1/2")
        XCTAssertEqual(resolveAgentPillSegment(half)?.accessibilityLabel ?? "", "1 of 2 agents working")

        let idleMix = deriveAgentTurnRoster(runs: [makeRun("r", .running, 1)], agents: [
            agent(id: "live", runID: "r", status: .running),
            agent(id: "idle", runID: "r", status: .idle),
        ])
        XCTAssertEqual(idleMix?.liveCount ?? -1, 1)
        XCTAssertEqual(idleMix?.settledCount ?? -1, 0)
        XCTAssertEqual(idleMix?.agents.count ?? -1, 2)
        XCTAssertEqual(resolveAgentPillSegment(idleMix)?.label ?? "", "1/2")

        let onlyIdle = deriveAgentTurnRoster(runs: [makeRun("r", .completed, 1)], agents: [agent(id: "idle", runID: "r", status: .idle)])
        XCTAssertEqual(onlyIdle?.liveCount ?? -1, 0)
        XCTAssertEqual(onlyIdle?.settledCount ?? -1, 0)
        XCTAssertEqual(resolveAgentPillSegment(onlyIdle)?.label ?? "", "0 done")
        XCTAssertEqual(resolveAgentPillSegment(onlyIdle)?.accessibilityLabel ?? "", "0 agents done")

        let twoDone = deriveAgentTurnRoster(runs: [makeRun("r", .completed, 1)], agents: [
            agent(id: "a", runID: "r", status: .completed),
            agent(id: "b", runID: "r", status: .failed),
        ])
        XCTAssertEqual(resolveAgentPillSegment(twoDone)?.label ?? "", "2 done")
        XCTAssertEqual(resolveAgentPillSegment(twoDone)?.accessibilityLabel ?? "", "2 agents done")
        let oneDone = deriveAgentTurnRoster(runs: [makeRun("r", .completed, 1)], agents: [agent(id: "a", runID: "r", status: .completed)])
        XCTAssertEqual(resolveAgentPillSegment(oneDone)?.label ?? "", "1 done")
        XCTAssertEqual(resolveAgentPillSegment(oneDone)?.accessibilityLabel ?? "", "1 agent done")

        XCTAssertNil(deriveAgentTurnRoster(runs: [], agents: []))
        XCTAssertNil(resolveAgentPillSegment(nil))
        XCTAssertNil(deriveAgentTurnRoster(runs: [makeRun("gone", .rolledBack, 1)], agents: [agent(id: "a", runID: "gone", status: .completed)]))

        let stale = deriveAgentTurnRoster(runs: [makeRun("old", .completed, 1, started: 10), makeRun("new", .completed, 2, started: 20)], agents: [agent(id: "a", runID: "old", status: .completed, isWorkflow: false, updatedAt: ms(50))])
        XCTAssertNotNil(stale)
        XCTAssertEqual(stale?.latestTurn ?? true, false)
        XCTAssertNil(resolveAgentPillSegment(stale))

        let kept = deriveAgentTurnRoster(runs: [makeRun("old", .completed, 1, started: 10), makeRun("new", .completed, 2, started: 20)], agents: [agent(id: "flow", runID: "old", status: .completed, workflowName: "Ship", isWorkflow: true, updatedAt: ms(50))])
        XCTAssertEqual(kept?.agents.map(\.id) ?? [], ["flow"])
        XCTAssertEqual(resolveAgentPillSegment(kept)?.label ?? "", "1 done")
    }

    func testRosterUsesLastActiveRunAndSortsByStartThenId() {
        let roster = deriveAgentTurnRoster(runs: [makeRun("high", .running, 9, started: 1), makeRun("last", .waiting, 1, started: 2)], agents: [
            agent(id: "b", runID: "high", status: .running, startedAt: ms(100)),
            agent(id: "a", runID: "last", status: .running, startedAt: ms(100)),
            agent(id: "c", runID: "last", status: .running, startedAt: ms(50)),
        ])
        XCTAssertEqual(roster?.runID ?? "", "last")
        XCTAssertEqual(roster?.turnActive ?? false, true)
        XCTAssertEqual(roster?.agents.map(\.id) ?? [], ["c", "a", "b"])
        let byOrdinal = deriveAgentTurnRoster(runs: [makeRun("old", .completed, 1, started: 5), makeRun("mid", .completed, 2, started: 6), makeRun("new", .completed, 4, started: 7)], agents: [agent(id: "kept", runID: "new", status: .completed)])
        XCTAssertEqual(byOrdinal?.runID ?? "", "new")
        XCTAssertEqual(byOrdinal?.latestTurn ?? false, true)
    }

    func testDisplayTitlePromptTitleAndDetailPreview() {
        XCTAssertEqual(formatSubagentDisplayTitle("Subagent: review"), "review")
        XCTAssertEqual(formatSubagentDisplayTitle("SUBAGENT:  spaced"), "spaced")
        XCTAssertEqual(formatSubagentDisplayTitle("/root/workspace/my_agent"), "My Agent")
        XCTAssertEqual(formatSubagentDisplayTitle("/root/workspace/my_agent/"), "My Agent")
        XCTAssertEqual(formatSubagentDisplayTitle("/root/a/b/cool__job"), "Cool Job")
        XCTAssertEqual(formatSubagentDisplayTitle("/home/me/my_agent"), "/home/me/my_agent")
        XCTAssertEqual(formatSubagentDisplayTitle("Already Fine"), "Already Fine")
        XCTAssertEqual(resolveAgentRow(agent(title: "  Subagent: /root/ws/my_agent  ", prompt: "unused prompt")).title, "My Agent")
        XCTAssertEqual(resolveAgentRow(agent(title: "   ", prompt: "   ")).title, "Subagent")
        XCTAssertEqual(resolveAgentRow(agent(title: nil, prompt: "  hello there  ")).title, "hello there")
        XCTAssertEqual(agentPromptTitle(String(repeating: "c", count: 80)), String(repeating: "c", count: 80))
        XCTAssertEqual(agentPromptTitle(String(repeating: "b", count: 81)), String(repeating: "b", count: 77) + "...")
        let emoji = "😀"
        let titled = agentPromptTitle(String(repeating: "a", count: 76) + emoji + "zzzzzzzz")
        XCTAssertEqual(titled, String(repeating: "a", count: 76) + "...")
        XCTAssertFalse(titled.contains(emoji))
        XCTAssertEqual(subagentDetailPreview(status: .running, progress: "hello   world", result: "nope") ?? "", "hello world")
        XCTAssertEqual(subagentDetailPreview(status: .completed, progress: "prog", result: "final answer") ?? "", "final answer")
        XCTAssertEqual(subagentDetailPreview(status: .completed, progress: "still going", result: "   ") ?? "", "still going")
        let block = fence() + nl() + "code" + nl() + fence()
        XCTAssertEqual(subagentDetailPreview(status: .running, progress: block, result: nil) ?? "", block)
        XCTAssertEqual(subagentDetailPreview(status: .running, progress: String(repeating: "a", count: 280), result: nil) ?? "", String(repeating: "a", count: 280))
        XCTAssertEqual(subagentDetailPreview(status: .running, progress: String(repeating: "a", count: 281), result: nil) ?? "", String(repeating: "a", count: 280) + "…")
        let split = String(repeating: "a", count: 279) + emoji + String(repeating: "b", count: 20)
        let clipped = subagentDetailPreview(status: .running, progress: split, result: nil) ?? ""
        XCTAssertEqual(clipped, String(repeating: "a", count: 279) + "…")
        XCTAssertFalse(clipped.contains(emoji))
        XCTAssertNil(subagentCardDetail("Child task ended with status failed"))
        XCTAssertNil(subagentCardDetail("   "))
        XCTAssertEqual(subagentCardDetail("hello world") ?? "", "hello world")
        XCTAssertNil(resolveAgentRow(agent(status: .completed, progress: "secret", result: "Child task ended with status failed")).detail)
        XCTAssertEqual(resolveAgentRow(agent(status: .running, progress: "hello   world", result: "nope")).detail ?? "", "hello world")
    }

    func testDurationAndElapsedHiddenWhenNilOrZero() {
        XCTAssertEqual(formatAgentDuration(milliseconds: 0), "1ms")
        XCTAssertEqual(formatAgentDuration(milliseconds: 9950), "10s")
        XCTAssertEqual(formatAgentDuration(milliseconds: 59500), "1m 0s")
        XCTAssertEqual(formatAgentDuration(milliseconds: 3_725_000), "1h 2m 5s")
        XCTAssertEqual(formatAgentDuration(milliseconds: 1500), "1.5s")
        XCTAssertNil(deriveAgentElapsedMs(status: .running, startedAt: nil, completedAt: ms(5_000), nowMs: 9_000))
        XCTAssertNil(deriveAgentElapsedMs(status: .completed, startedAt: ms(1_000), completedAt: nil, nowMs: 9_000))
        XCTAssertEqual(deriveAgentElapsedMs(status: .completed, startedAt: ms(1_000), completedAt: ms(1_000), nowMs: 9_000) ?? -1.0, 0.0, accuracy: 0.001)
        XCTAssertEqual(deriveAgentElapsedMs(status: .running, startedAt: ms(1_000), completedAt: nil, nowMs: 6_000) ?? -1.0, 5_000.0, accuracy: 0.001)
        let hidden = resolveAgentSheetRow(agent(status: .completed, startedAt: ms(1_000), completedAt: ms(1_000)), environmentID: "env", resolveHost: { _ in "env" }, nowMs: 9_000, metadata: "Codex · gpt")
        XCTAssertNil(hidden.elapsedLabel)
        XCTAssertEqual(hidden.metadata ?? "", "Codex · gpt")
        let shown = resolveAgentSheetRow(agent(status: .completed, startedAt: ms(1_000), completedAt: ms(10_950)), environmentID: "env", resolveHost: { _ in nil }, nowMs: 20_000, metadata: nil)
        XCTAssertEqual(shown.elapsedLabel ?? "", "10s")
        XCTAssertNil(shown.metadata)
        XCTAssertNil(resolveAgentSheetRow(agent(status: .running, startedAt: nil), environmentID: "env", resolveHost: { _ in nil }, nowMs: 5_000, metadata: nil).elapsedLabel)
    }

    func testStopTargetsConfirmationAndOpenHints() {
        let local = agent(id: "a1", threadID: "t-parent", status: .running, childThreadID: "child-1")
        XCTAssertEqual(resolveAgentStopTarget(local), .agent(threadID: "t-parent", subagentID: "a1") as AgentStopTarget?)
        XCTAssertEqual(resolveAgentStopTarget(agent(status: .waiting, childThreadID: "child-1")), .agent(threadID: "t-parent", subagentID: "a1") as AgentStopTarget?)
        XCTAssertNil(resolveAgentStopTarget(agent(status: .completed, childThreadID: "child-1")))
        XCTAssertNil(resolveAgentStopTarget(agent(status: .running, childThreadID: nil)))
        XCTAssertNil(resolveAgentStopTarget(agent(status: .idle, childThreadID: "child-1")))
        let workflow = agent(id: "flow", status: .running, workflowName: "Ship", isWorkflow: true, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "task-9")
        XCTAssertEqual(resolveAgentStopTarget(workflow), .workflow(threadID: "t-parent", subagentID: "flow") as AgentStopTarget?)
        XCTAssertNil(resolveAgentStopTarget(agent(status: .waiting, isWorkflow: true, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "task-9")))
        XCTAssertNil(resolveAgentStopTarget(agent(status: .running, isWorkflow: true, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "")))
        XCTAssertNil(resolveAgentStopTarget(agent(status: .running, isWorkflow: true, origin: .appOwned, driver: "claudeAgent", nativeTaskID: "task-9")))
        let native = agent(id: "native", runID: "run-1", status: .running, childThreadID: nil, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "native-1", nativeRefStrong: true)
        XCTAssertEqual(resolveAgentStopTarget(native), .agent(threadID: "t-parent", subagentID: "native") as AgentStopTarget?)
        XCTAssertNil(resolveAgentStopTarget(agent(status: .running, childThreadID: nil, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "native-1", nativeRefStrong: false)))
        XCTAssertNil(resolveAgentStopTarget(agent(runID: nil, status: .running, childThreadID: nil, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "native-1", nativeRefStrong: true)))
        let agentConfirm = agentStopConfirmation(for: agent(title: "Review"), target: .agent(threadID: "t-parent", subagentID: "a1"))
        XCTAssertEqual(agentConfirm.title, "Stop agent?")
        XCTAssertEqual(agentConfirm.message, "Stop Review?")
        XCTAssertEqual(agentConfirm.confirmLabel, "Stop")
        XCTAssertEqual(agentConfirm.failureTitle, "Could not stop agent")
        XCTAssertEqual(agentConfirm.accessibilityLabel(stopping: false), "Stop agent Review")
        XCTAssertEqual(agentConfirm.accessibilityLabel(stopping: true), "Stopping agent Review")
        let flowConfirm = agentStopConfirmation(for: agent(title: "Ignored", workflowName: "Ship", isWorkflow: true), target: .workflow(threadID: "t-parent", subagentID: "flow"))
        XCTAssertEqual(flowConfirm.title, "Stop workflow?")
        XCTAssertEqual(flowConfirm.message, "Every running agent in Ship stops.")
        XCTAssertEqual(flowConfirm.failureTitle, "Could not stop workflow")
        XCTAssertEqual(flowConfirm.accessibilityLabel(stopping: false), "Stop workflow Ship")
        let openLocal = resolveAgentSheetRow(local, environmentID: "env", resolveHost: { _ in "other" }, nowMs: 5_000, metadata: nil)
        XCTAssertEqual(openLocal.openTarget, AgentOpenTarget(environmentID: "env", threadID: "child-1") as AgentOpenTarget?)
        XCTAssertEqual(openLocal.openHint, "Opens this agent's thread")
        XCTAssertEqual(openLocal.stop, .agent(threadID: "t-parent", subagentID: "a1") as AgentStopTarget?)
        let provider = resolveAgentSheetRow(agent(childThreadID: nil, remoteHost: nil), environmentID: "env", resolveHost: { _ in "env" }, nowMs: 5_000, metadata: nil)
        XCTAssertNil(provider.openTarget)
        XCTAssertEqual(provider.openHint, "Provider-managed agent. Its work appears in the transcript.")
        let remoteMissing = resolveAgentSheetRow(agent(childThreadID: "should-not-use", remoteHost: "pen", remoteThreadID: nil), environmentID: "env", resolveHost: { _ in "remote-env" }, nowMs: 5_000, metadata: nil)
        XCTAssertNil(remoteMissing.openTarget)
        XCTAssertEqual(remoteMissing.openHint, "Runs on pen. Connect to it to open this agent's thread.")
        let remoteClosed = resolveAgentSheetRow(agent(childThreadID: "should-not-use", remoteHost: "pen", remoteThreadID: "rt"), environmentID: "env", resolveHost: { _ in nil }, nowMs: 5_000, metadata: nil)
        XCTAssertNil(remoteClosed.openTarget)
        let remoteOpen = resolveAgentSheetRow(agent(childThreadID: "should-not-use", remoteHost: "pen", remoteThreadID: "rt"), environmentID: "env", resolveHost: { host in host == "pen" ? "remote-env" : nil }, nowMs: 5_000, metadata: nil)
        XCTAssertEqual(remoteOpen.openTarget, AgentOpenTarget(environmentID: "remote-env", threadID: "rt") as AgentOpenTarget?)
        XCTAssertEqual(remoteOpen.openHint, "Opens this agent's thread")
    }

    func testLaunchSummaryDotsPageRouteUnsentAndMore() {
        XCTAssertEqual(LaunchFoldConstants.page, 25)
        XCTAssertEqual(LaunchFoldConstants.maxDots, 8)
        XCTAssertEqual(LaunchFoldConstants.indent, 16)
        let summary = summarizeLaunchGroup([.working, .attention, .finished])
        XCTAssertEqual(summary.count, 3)
        XCTAssertEqual(summary.running, 1)
        XCTAssertEqual(summary.attention, 1)
        XCTAssertEqual(summary.text, "3 threads · 1 running · 1 needs you")
        XCTAssertEqual(summary.dots, [.working, .attention, .finished])
        XCTAssertEqual(summarizeLaunchGroup([.finished]).text, "1 thread")
        XCTAssertEqual(summarizeLaunchGroup([.attention]).text, "1 thread · 1 needs you")
        XCTAssertEqual(summarizeLaunchGroup([.attention, .attention]).text, "2 threads · 2 need you")
        XCTAssertEqual(summarizeLaunchGroup([.working]).text, "1 thread · 1 running")
        let many = Array(repeating: LaunchChildState.working, count: 10)
        let capped = summarizeLaunchGroup(many)
        XCTAssertEqual(capped.states.count, 10)
        XCTAssertEqual(capped.dots.count, 8)
        XCTAssertEqual(capped.dots, Array(many.prefix(8)))
        let withUnsent = summarizeLaunchGroup([.working, .attention, .finished], unsent: 4)
        XCTAssertEqual(withUnsent.count, 7)
        XCTAssertEqual(withUnsent.running, 1)
        XCTAssertEqual(withUnsent.attention, 1)
        XCTAssertEqual(withUnsent.dots.count, 3)
        XCTAssertEqual(withUnsent.text, "7 threads · 1 running · 1 needs you")
        let page = layoutLaunchGroup(Array(0..<30), expanded: true, routeIndex: nil, unsent: 0)
        XCTAssertEqual(page.shown, Array(0..<25))
        XCTAssertEqual(page.hiddenCount, 5)
        XCTAssertEqual(launchMoreLabel(hidden: 5, locale: Locale(identifier: "en")).text, "+5 more")
        XCTAssertEqual(launchMoreLabel(hidden: 5, locale: Locale(identifier: "en")).accessibility, "Show 5 more of 5 launched threads")
        let routed = layoutLaunchGroup(Array(0..<30), expanded: true, routeIndex: 27, unsent: 0)
        XCTAssertEqual(routed.shown, Array(0..<25) + [27])
        XCTAssertEqual(routed.hiddenCount, 4)
        let injected = layoutLaunchGroup(Array(0..<10), expanded: true, limit: 5, routeIndex: 7, unsent: 0)
        XCTAssertEqual(injected.shown, [0, 1, 2, 3, 4, 7])
        XCTAssertEqual(injected.shown.count, 6)
        let collapsed = layoutLaunchGroup([1, 2, 3], expanded: false, limit: 25, routeIndex: 2, unsent: 9)
        XCTAssertEqual(collapsed.shown, [Int]())
        XCTAssertEqual(collapsed.hiddenCount, 0)
        let unsentLayout = layoutLaunchGroup([0, 1, 2], expanded: true, unsent: 4)
        XCTAssertEqual(unsentLayout.shown, [0, 1, 2])
        XCTAssertEqual(unsentLayout.hiddenCount, 4)
        XCTAssertEqual(launchMoreLabel(hidden: 30, locale: Locale(identifier: "en")).text, "+25 more")
        XCTAssertEqual(launchMoreLabel(hidden: 30, locale: Locale(identifier: "en")).accessibility, "Show 25 more of 30 launched threads")
    }

    func testLaunchSummaryAndLayoutWithAuthoritativeTotalAndUnloadedCounts() {
        // Collapsed group with zero loaded rows displays authoritative totals and synthesizes up to 8 dots
        // (attention first, then working, then finished) without loading 1,000 rows.
        let collapsedSummary = summarizeLaunchGroup([], totalCount: 1_000, runningCount: 25, attentionCount: 3)
        XCTAssertEqual(collapsedSummary.count, 1_000)
        XCTAssertEqual(collapsedSummary.running, 25)
        XCTAssertEqual(collapsedSummary.attention, 3)
        XCTAssertEqual(collapsedSummary.dots, [
            .attention, .attention, .attention,
            .working, .working, .working, .working, .working,
        ])
        XCTAssertEqual(collapsedSummary.text, "1000 threads · 25 running · 3 need you")

        // Smaller collapsed group synthesizes attention, working, then finished dots up to min(8, count).
        let smallCollapsed = summarizeLaunchGroup([], totalCount: 5, runningCount: 1, attentionCount: 2)
        XCTAssertEqual(smallCollapsed.count, 5)
        XCTAssertEqual(smallCollapsed.dots, [.attention, .attention, .working, .finished, .finished])

        // P2-1: Overlapping running + attention counts never inflate count past authoritative totalCount.
        let overlapping = summarizeLaunchGroup([], totalCount: 10, runningCount: 6, attentionCount: 7)
        XCTAssertEqual(overlapping.count, 10)
        XCTAssertEqual(overlapping.attention, 7)
        XCTAssertEqual(overlapping.running, 3)
        XCTAssertEqual(overlapping.dots, [
            .attention, .attention, .attention, .attention,
            .attention, .attention, .attention, .working,
        ])
        XCTAssertEqual(overlapping.text, "10 threads · 3 running · 7 need you")

        // Partially loaded group (25 of 1,000 loaded) avoids double counting when both totalCount and unloadedCount are supplied.
        let partialStates = Array(repeating: LaunchChildState.working, count: 5)
            + Array(repeating: LaunchChildState.finished, count: 20)
        let partialSummary = summarizeLaunchGroup(
            partialStates,
            totalCount: 1_000,
            runningCount: 25,
            unloadedCount: 975
        )
        XCTAssertEqual(partialSummary.count, 1_000)
        XCTAssertEqual(partialSummary.running, 25)
        XCTAssertEqual(partialSummary.attention, 0)
        XCTAssertEqual(partialSummary.dots.count, LaunchFoldConstants.maxDots)
        XCTAssertEqual(partialSummary.text, "1000 threads · 25 running")

        let partialLayout = layoutLaunchGroup(
            Array(0..<25),
            expanded: true,
            limit: 25,
            totalCount: 1_000,
            unloadedCount: 975
        )
        XCTAssertEqual(partialLayout.shown, Array(0..<25))
        XCTAssertEqual(partialLayout.hiddenCount, 975)
        XCTAssertEqual(launchMoreLabel(hidden: partialLayout.hiddenCount, locale: Locale(identifier: "en")).text, "+25 more")
        XCTAssertEqual(launchMoreLabel(hidden: partialLayout.hiddenCount, locale: Locale(identifier: "en")).accessibility, "Show 25 more of 975 launched threads")

        // More loaded items than page limit still report exact total - shown without double counting.
        let overLimitLayout = layoutLaunchGroup(
            Array(0..<30),
            expanded: true,
            limit: 25,
            totalCount: 1_000,
            unloadedCount: 970
        )
        XCTAssertEqual(overLimitLayout.shown, Array(0..<25))
        XCTAssertEqual(overLimitLayout.hiddenCount, 975)

        // Without totalCount, unloadedCount alone supplies remaining hidden rows.
        let unloadedOnlyLayout = layoutLaunchGroup(
            Array(0..<25),
            expanded: true,
            limit: 25,
            unloadedCount: 975
        )
        XCTAssertEqual(unloadedOnlyLayout.shown, Array(0..<25))
        XCTAssertEqual(unloadedOnlyLayout.hiddenCount, 975)
    }

    func testLaunchFoldPredicates() {
        XCTAssertTrue(foldsUnderLauncher(launchedByKind: "launch", via: nil, isSubagentLineage: false, pinned: false))
        XCTAssertTrue(foldsUnderLauncher(launchedByKind: "launch", via: "ssh", isSubagentLineage: false, pinned: false))
        XCTAssertFalse(foldsUnderLauncher(launchedByKind: "launch", via: "delegate_task", isSubagentLineage: false, pinned: false))
        XCTAssertFalse(foldsUnderLauncher(launchedByKind: "launch", via: nil, isSubagentLineage: true, pinned: false))
        XCTAssertFalse(foldsUnderLauncher(launchedByKind: "launch", via: nil, isSubagentLineage: false, pinned: true))
        XCTAssertFalse(foldsUnderLauncher(launchedByKind: nil, via: nil, isSubagentLineage: false, pinned: false))
        XCTAssertTrue(isRemoteDelegatedChild(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: "env-1", isSubagentLineage: false))
        XCTAssertFalse(isRemoteDelegatedChild(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: nil, isSubagentLineage: false))
        XCTAssertFalse(isRemoteDelegatedChild(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: "env-1", isSubagentLineage: true))
        XCTAssertFalse(isRemoteDelegatedChild(launchedByKind: "launch", via: "ssh", launcherEnvironmentID: "env-1", isSubagentLineage: false))
        XCTAssertTrue(foldsUnderLauncherRow(launchedByKind: "launch", via: nil, launcherEnvironmentID: nil, isSubagentLineage: false, pinned: false))
        XCTAssertTrue(foldsUnderLauncherRow(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: "env-1", isSubagentLineage: false, pinned: false))
        XCTAssertFalse(foldsUnderLauncherRow(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: "env-1", isSubagentLineage: false, pinned: true))
        XCTAssertFalse(foldsUnderLauncherRow(launchedByKind: "launch", via: "delegate_task", launcherEnvironmentID: nil, isSubagentLineage: false, pinned: false))
        XCTAssertFalse(staysFoldedUnderLauncher(childLift: .working, childSettled: false, launcherSnoozed: true, launcherSettled: false))
        XCTAssertFalse(staysFoldedUnderLauncher(childLift: nil, childSettled: false, launcherSnoozed: false, launcherSettled: true))
        XCTAssertFalse(staysFoldedUnderLauncher(childLift: .unseen, childSettled: false, launcherSnoozed: false, launcherSettled: true))
        XCTAssertTrue(staysFoldedUnderLauncher(childLift: .unseen, childSettled: true, launcherSnoozed: false, launcherSettled: true))
        XCTAssertTrue(staysFoldedUnderLauncher(childLift: .working, childSettled: false, launcherSnoozed: false, launcherSettled: true))
        XCTAssertTrue(staysFoldedUnderLauncher(childLift: nil, childSettled: false, launcherSnoozed: true, launcherSettled: false))
    }

    func testTriggerDetectionBoundariesCodeAndEmojiOffsets() {
        let mention = detected("@files", units("@files"))
        XCTAssertEqual(mention.kind, .path)
        XCTAssertEqual(mention.query, "files")
        XCTAssertEqual(mention.rangeStart, 0)
        let skill = detected("$build", units("$build"))
        XCTAssertEqual(skill.kind, .skill)
        XCTAssertEqual(skill.query, "build")
        let command = detected("/status", units("/status"))
        XCTAssertEqual(command.kind, .slashCommand)
        XCTAssertEqual(command.query, "status")
        let pull = detected("#12", units("#12"))
        XCTAssertEqual(pull.kind, .pullRequest)
        XCTAssertEqual(pull.query, "12")
        XCTAssertEqual(pull.rangeStart, 0)
        let wrappedPull = detected("(#12", units("(#12"))
        XCTAssertEqual(wrappedPull.kind, .pullRequest)
        XCTAssertEqual(wrappedPull.query, "12")
        XCTAssertEqual(wrappedPull.rangeStart, 1)
        XCTAssertNil(detectComposerTrigger(text: "hello", cursorUTF16: 3))
        let mid = detected("hello @wonderful", 10)
        XCTAssertEqual(mid.query, "won")
        XCTAssertEqual(mid.rangeEnd, 10)
        XCTAssertEqual(mid.rangeStart, 6)
        XCTAssertEqual(detected("@one two three", units("@one two three")).query, "one two three")
        XCTAssertNil(detectComposerTrigger(text: "@one two three four", cursorUTF16: units("@one two three four")))
        XCTAssertNil(detectComposerTrigger(text: "@foo  bar", cursorUTF16: units("@foo  bar")))
        let query32 = String(repeating: "a", count: 32)
        XCTAssertEqual(detected("@" + query32, units("@" + query32)).query, query32)
        let query33 = String(repeating: "b", count: 33)
        XCTAssertNil(detectComposerTrigger(text: "@" + query33, cursorUTF16: units("@" + query33)))
        let emoji = "😀"
        let emojiOk = "@" + String(repeating: emoji, count: 16)
        XCTAssertEqual(detected(emojiOk, units(emojiOk)).query, String(repeating: emoji, count: 16))
        let emojiToo = "@" + String(repeating: emoji, count: 17)
        XCTAssertNil(detectComposerTrigger(text: emojiToo, cursorUTF16: units(emojiToo)))
        let prefixed = emoji + " @hi"
        let prefixedTrigger = detected(prefixed, units(prefixed))
        XCTAssertEqual(prefixedTrigger.rangeStart, 3)
        XCTAssertEqual(prefixedTrigger.query, "hi")
        XCTAssertEqual(prefixedTrigger.kind, .path)
        XCTAssertEqual(detected("(@files", units("(@files")).query, "files")
        let parenSkill = detected("($build", units("($build"))
        XCTAssertEqual(parenSkill.kind, .skill)
        XCTAssertEqual(parenSkill.query, "build")
        XCTAssertEqual(detected("see (@files", units("see (@files")).rangeStart, 5)
        XCTAssertNil(detectComposerTrigger(text: "a@b.com", cursorUTF16: units("a@b.com")))
        XCTAssertNil(detectComposerTrigger(text: "foo$bar", cursorUTF16: units("foo$bar")))
        XCTAssertNil(detectComposerTrigger(text: "$5", cursorUTF16: units("$5")))
        XCTAssertNil(detectComposerTrigger(text: "$10k", cursorUTF16: units("$10k")))
        XCTAssertNil(detectComposerTrigger(text: "€9.99", cursorUTF16: units("€9.99")))
        XCTAssertNil(detectComposerTrigger(text: "($5)", cursorUTF16: units("($5)")))
        XCTAssertNil(detectComposerTrigger(text: "$!", cursorUTF16: units("$!")))
        XCTAssertTrue(isCurrencyAmountQuery("5"))
        XCTAssertTrue(isCurrencyAmountQuery("10k"))
        XCTAssertTrue(isCurrencyAmountQuery("9.99"))
        XCTAssertTrue(isCurrencyAmountQuery("5)"))
        XCTAssertFalse(isCurrencyAmountQuery("!"))
        XCTAssertFalse(isCurrencyAmountQuery("build"))
        XCTAssertNil(detectComposerTrigger(text: "/a/b", cursorUTF16: units("/a/b")))
        XCTAssertNil(detectComposerTrigger(text: "/a/b", cursorUTF16: 2))
        XCTAssertEqual(detected("/ab", 2).query, "a")
        let inline = "use " + tick() + "@hi" + tick() + " now"
        let inlineCursor = units("use " + tick() + "@h")
        XCTAssertTrue(isCursorInMarkdownCode(text: inline, cursorUTF16: inlineCursor))
        XCTAssertNil(detectComposerTrigger(text: inline, cursorUTF16: inlineCursor))
        XCTAssertEqual(detected("use @hi now", units("use @hi")).query, "hi")
        let fenced = fence() + nl() + "@abc" + nl() + fence() + nl()
        let inside = units(fence() + nl() + "@")
        XCTAssertTrue(isCursorInMarkdownCode(text: fenced, cursorUTF16: inside))
        XCTAssertNil(detectComposerTrigger(text: fenced, cursorUTF16: inside))
        let after = fence() + nl() + "code" + nl() + fence() + nl() + "@hi"
        XCTAssertFalse(isCursorInMarkdownCode(text: after, cursorUTF16: units(after)))
        XCTAssertEqual(detected(after, units(after)).query, "hi")
        XCTAssertNil(detectComposerTrigger(text: "@hi", cursorUTF16: 0))
    }

    func testReplaceRangeAndTriggerActions() {
        let replaced = replaceTriggerRange(text: "Hello @name world", start: 6, end: 11, insertion: "Ada")
        XCTAssertEqual(replaced.text, "Hello Ada world")
        XCTAssertEqual(replaced.cursorUTF16, 10)
        XCTAssertEqual(replaceTriggerRange(text: "AAA @q  BBB", start: 4, end: 6, insertion: "Z").text, "AAA Z  BBB")
        XCTAssertEqual(replaceTriggerRange(text: "PRE @q POST", start: 4, end: 6, insertion: "Zap").text, "PRE Zap POST")
        let emoji = "😀"
        let emojiInsert = replaceTriggerRange(text: "X@qY", start: 1, end: 3, insertion: emoji, appendSpace: false, swallowTrailingSpace: false)
        XCTAssertEqual(emojiInsert.text, "X" + emoji + "Y")
        XCTAssertEqual(emojiInsert.cursorUTF16, 3)
        let prefixed = applyComposerTriggerAction(.insertPrefix("@skill:"), trigger: ComposerTrigger(kind: .path, query: "", rangeStart: 4, rangeEnd: 5), text: "see @ here")
        XCTAssertEqual(prefixed.text, "see @skill: here")
        XCTAssertNil(prefixed.command)
        let cleared = applyComposerTriggerAction(.clearToken(command: "clear"), trigger: ComposerTrigger(kind: .slashCommand, query: "clear", rangeStart: 4, rangeEnd: 10), text: "AAA /clear BBB")
        XCTAssertEqual(cleared.text, "AAA BBB")
        XCTAssertEqual(cleared.command ?? "", "clear")
        XCTAssertEqual(cleared.cursorUTF16, 4)
        let inserted = applyComposerTriggerAction(.insert("/side"), trigger: ComposerTrigger(kind: .slashCommand, query: "si", rangeStart: 4, rangeEnd: 7), text: "AAA /si BBB")
        XCTAssertEqual(inserted.text, "AAA /side BBB")
        XCTAssertNil(inserted.command)
    }

    func testSlashRowsClearTokenAndSkillPrefixAppend() {
        let names = ["model", "status", "board", "usage-limits", "plan", "default", "clear", "fork", "side"]
        let rows = rankComposerTriggerRows(trigger: trigger(.slashCommand, ""), candidates: names.map { slashCommand($0) } + [skillNamed("commit")])
        XCTAssertEqual(rows.map(\.title), names.map { "/" + $0 } + ["/skill:commit"])
        for name in ["model", "status", "board", "usage-limits", "plan", "default", "clear", "fork"] {
            XCTAssertEqual(rows.first { $0.id == "cmd:" + name }?.action, .clearToken(command: name) as ComposerTriggerAction?)
        }
        XCTAssertEqual(rows.first { $0.id == "cmd:side" }?.action, .insert("/side") as ComposerTriggerAction?)
        XCTAssertEqual(rows.last?.action, .insert("$commit") as ComposerTriggerAction?)
        XCTAssertEqual(rows.last?.section ?? "", "Skills")
        let ordered = rankComposerTriggerRows(trigger: trigger(.slashCommand, ""), candidates: [slashCommand("zebra"), slashCommand("alpha")])
        XCTAssertEqual(ordered.map(\.title), ["/zebra", "/alpha"])
        let scored = rankComposerTriggerRows(trigger: trigger(.slashCommand, "go"), candidates: [slashCommand("goat"), slashCommand("go")])
        XCTAssertEqual(scored.map(\.title), ["/go", "/goat"])
        let tied = rankComposerTriggerRows(trigger: trigger(.slashCommand, "alpha"), candidates: [slashCommand("alpha", id: "first"), slashCommand("alpha", id: "second")])
        XCTAssertEqual(tied.map(\.id), ["first", "second"])
        let appended = rankComposerTriggerRows(trigger: trigger(.slashCommand, "sk"), candidates: [slashCommand("sky"), slashCommand("model"), skillNamed("skip"), skillNamed("other")])
        XCTAssertEqual(appended.map(\.title), ["/sky", "/skill:skip", "/skill:other"])
        XCTAssertEqual(appended.map(\.action), [.insert("/sky"), .insert("$skip"), .insert("$other")])
    }

    func testMentionRankingCapsPriorsCategoriesAndModels() {
        assertScore("hello", "Hello", 1)
        assertScore("hello", "hello world", 0.92)
        assertScore("go", "-go", 0.82)
        assertScore("hello", "xxhello", 0.62)
        assertScore("ac", "abc", 0.475)
        assertScore("ㅎㄱ", "한글", 0.92)
        assertScore("ㅎ", "한글", 0.84)
        assertScore("ㄱ", "한글", 0.72)
        assertScore("vsc", "Visual Studio Code", 0.78)
        assertScore("cafe", "Café", 1)
        XCTAssertEqual(scoreTriggerCandidate(query: "alpha", primary: "zzzz", aliases: ["alpha"]) ?? -1.0, 0.96, accuracy: 0.000_000_1)
        XCTAssertNil(scoreTriggerCandidate(query: "zzz", primary: "alpha"))
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "alpha"), candidates: [cand("file", .file, "alpha"), cand("skill", .skill, "alpha")]).map(\.id), ["skill", "file"])
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "alpha"), candidates: [cand("model", .model, "alpha"), cand("file", .file, "alpha")]).map(\.id), ["file", "model"])
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "alpha"), candidates: [cand("skill", .skill, "alphabet"), cand("file", .file, "alpha")]).map(\.id), ["file", "skill"])
        var capped: [ComposerTriggerCandidate] = []
        for name in ["x1", "x2", "x3"] {
            capped.append(cand("cap-" + name, .capability, name))
            capped.append(cand("skill-" + name, .skill, name))
            capped.append(cand("file-" + name, .file, name))
        }
        let capRows = rankComposerTriggerRows(trigger: trigger(.path, "x"), candidates: capped)
        XCTAssertEqual(capRows.count, 8)
        XCTAssertEqual(capRows.map(\.id), ["cap-x1", "cap-x2", "cap-x3", "skill-x1", "skill-x2", "skill-x3", "file-x1", "file-x2"])
        XCTAssertEqual(capRows.map(\.section), ["Capabilities", "Capabilities", "Capabilities", "Skills", "Skills", "Skills", "Files & folders", "Files & folders"])
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "pre"), candidates: ["pre-a", "pre-b", "pre-c", "pre-d"].map { cand($0, .file, $0) }).map(\.id), ["pre-a", "pre-b", "pre-c"])
        var files: [ComposerTriggerCandidate] = []
        for index in 0..<25 {
            let title = index < 10 ? "f0" + String(index) : "f" + String(index)
            files.append(cand("file-" + title, .file, title))
        }
        files.append(cand("sk", .skill, "skillname"))
        let prefixRows = rankComposerTriggerRows(trigger: trigger(.path, "file:"), candidates: files)
        XCTAssertEqual(prefixRows.count, 20)
        XCTAssertTrue(prefixRows.allSatisfy { $0.section == "Files & folders" })
        XCTAssertFalse(prefixRows.contains { $0.id == "sk" })
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "z"), candidates: [cand("model", .model, "z"), cand("skill", .skill, "zoom")]).map(\.id), ["skill"])
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "zo"), candidates: [cand("skill", .skill, "zoom"), cand("model", .model, "zo")]).map(\.id), ["model", "skill"])
        let bare = rankComposerTriggerRows(trigger: trigger(.path, ""), candidates: [
            cand("phone", .capability, "Phone", subtitle: "Use the phone"),
            cand("browser", .capability, "Browser", subtitle: "Browse"),
            cand("sk", .skill, "Commit"),
        ])
        XCTAssertEqual(bare.map(\.title), ["Phone", "Browser", "Skills", "Apps", "Files", "Threads"])
        XCTAssertEqual(bare.map(\.section), ["Capabilities", "Capabilities", "Categories", "Categories", "Categories", "Categories"])
        let categoryRows = bare.dropFirst(2)
        XCTAssertEqual(categoryRows.map { $0.subtitle ?? "" }, ["Browse available skills", "Mention a running application", "Search files and folders in this workspace", "Reference another conversation thread"])
        XCTAssertEqual(categoryRows.map(\.action), [.insertPrefix("@skill:"), .insertPrefix("@app:"), .insertPrefix("@file:"), .insertPrefix("@thread:")])
        XCTAssertEqual(composerBareMentionCategories.map(\.title), ["Skills", "Apps", "Files", "Threads"])
        XCTAssertEqual(rankComposerTriggerRows(trigger: trigger(.path, "phone"), candidates: [cand("phone", .capability, "Phone", subtitle: "Use the phone")]).map(\.title), ["Phone"])
        let parsed = parseMentionQuery("  Files: readme")
        XCTAssertEqual(parsed.prefix, .file as ComposerMentionPrefix?)
        XCTAssertEqual(parsed.query, "readme")
        let unknown = parseMentionQuery("nope:x")
        XCTAssertNil(unknown.prefix)
        XCTAssertEqual(unknown.query, "nope:x")
        XCTAssertEqual(parseMentionQuery("skills: a").prefix, .skill as ComposerMentionPrefix?)
        XCTAssertEqual(parseMentionQuery("skills: a").query, "a")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .path, isLoading: true, query: ""), "Searching files…")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .skill, isLoading: true, query: ""), "Loading…")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .pullRequest, isLoading: false, query: "12"), "No pull requests matching " + q("#12") + ".")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .pullRequest, isLoading: false, query: " "), "No matching pull requests.")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .path, isLoading: false, query: "build"), "No matching mentions for " + q("@build") + ".")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .path, isLoading: false, query: ""), "No matching mentions.")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .skill, isLoading: false, query: "build"), "No skills matching " + q("$build") + ".")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .skill, isLoading: false, query: ""), "No skills found.")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .slashCommand, isLoading: false, query: "build"), "No command or skill matching " + q("/build") + ".")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: .slashCommand, isLoading: false, query: ""), "No matching commands.")
        XCTAssertEqual(composerTriggerEmptyMessage(kind: nil, isLoading: false, query: ""), "No results.")
    }

    func testFileLinkSerializationAndCapsuleChrome() {
        XCTAssertEqual(serializeComposerFileLink("src/App.tsx"), "[App.tsx](src/App.tsx)")
        XCTAssertEqual(serializeComposerFileLink("Makefile"), "[Makefile](Makefile)")
        XCTAssertEqual(serializeComposerFileLink("README"), "[README](README)")
        XCTAssertEqual(serializeComposerFileLink("notes"), "[notes](./notes)")
        XCTAssertEqual(serializeComposerFileLink("file.ts:12"), "[file.ts:12](./file.ts:12)")
        XCTAssertEqual(serializeComposerFileLink("http:foo"), "[http:foo](./http:foo)")
        XCTAssertEqual(serializeComposerFileLink("my_file.md"), "[my" + slashMark() + "_file.md](my_file.md)")
        XCTAssertEqual(serializeComposerFileLink("a*b.md"), "[a" + slashMark() + "*b.md](./a*b.md)")
        XCTAssertEqual(serializeComposerFileLink("weird&name.md"), "[weird" + slashMark() + "&name.md](./weird%26name.md)")
        XCTAssertEqual(serializeComposerFileLink("a[b].md"), "[a&#91;b&#93;.md](a%5Bb%5D.md)")
        XCTAssertEqual(serializeComposerFileLink("my file.ts"), "[my file.ts](my%20file.ts)")
        XCTAssertEqual(serializeComposerFileLink("/root/file.ts"), "[file.ts](/root/file.ts)")
        XCTAssertEqual(serializeComposerFileLink("C:/Windows/a.txt"), "[a.txt](C:/Windows/a.txt)")
        XCTAssertEqual(serializeComposerFileLink("dir/(group)/page.tsx"), "[page.tsx](dir/%28group%29/page.tsx)")
        XCTAssertEqual(serializeComposerFileLink("src/.../a.ts"), "[a.ts](./src/.../a.ts)")
        XCTAssertEqual(SubagentCapsuleChrome.resolve(isIOS26: true), .liquidGlass)
        XCTAssertEqual(SubagentCapsuleChrome.resolve(isIOS26: false), .frostedFallback)
    }

    /// The sheet's per-row stop confirm comes from the model (SubagentStopButton.tsx:32-59): a workflow is named by its workflow.
    func testSheetRowCarriesModelStopConfirmation() {
        let flow = agent(title: "Phase one", status: .running, childThreadID: nil, workflowName: "Ship", isWorkflow: true, origin: .providerNative, driver: "claudeAgent", nativeTaskID: "n1")
        let row = resolveAgentSheetRow(flow, environmentID: "env", resolveHost: { _ in nil }, nowMs: 5_000, metadata: nil)
        XCTAssertEqual(row.stopConfirmation?.message, "Every running agent in Ship stops.")
        XCTAssertEqual(row.stopConfirmation?.accessibilityLabel(stopping: true), "Stopping workflow Ship")
        let done = resolveAgentSheetRow(agent(status: .completed), environmentID: "env", resolveHost: { _ in nil }, nowMs: 5_000, metadata: nil)
        XCTAssertNil(done.stopConfirmation)
    }
}
