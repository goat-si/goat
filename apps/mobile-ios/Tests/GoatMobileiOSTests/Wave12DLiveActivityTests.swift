import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Live Activity (localAgentActivity.ts, penLiveActivityBridge.ts, localAgentActivityRuntime.ts)

final class Wave12DLiveActivityModelTests: XCTestCase {
    func testPhaseTableMatchesRN() {
        XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", approvals: true, input: true), now: t0), .waitingForApproval)
        XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", input: true), now: t0), .waitingForInput)
        XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", run: "waiting"), now: t0), .running)
        for status in ["preparing", "queued", "starting"] {
            XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", run: status), now: t0), .starting)
        }
        XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", run: "completed", endedAgo: 600), now: t0), .completed)
        XCTAssertNil(LocalAgentActivity.phase(for: thread("a", run: "completed", endedAgo: 601), now: t0))
        XCTAssertEqual(LocalAgentActivity.phase(for: thread("a", run: "failed", endedAgo: 10), now: t0), .failed)
        XCTAssertNil(LocalAgentActivity.phase(for: thread("a", run: "failed", endedAgo: nil), now: t0))
        XCTAssertNil(LocalAgentActivity.phase(for: thread("a", run: "interrupted"), now: t0))
        XCTAssertNil(LocalAgentActivity.phase(for: thread("a", run: nil), now: t0))
        XCTAssertEqual(
            AgentActivityPhase.allCases.map(LocalAgentActivity.statusLabel),
            ["Connecting", "Working", "Approval", "Input", "Done", "Failed", "Waiting"]
        )
        XCTAssertEqual(AgentActivityPhase.waitingForApproval.rawValue, "waiting_for_approval")
        XCTAssertEqual(LocalAgentActivity.recentEndInterval, 600)
        XCTAssertEqual(LocalAgentActivity.maxRows, 4)
    }

    func testBuildRanksCapsAndCountsLikeRN() throws {
        let content = try XCTUnwrap(LocalAgentActivity.build(threads: [
            thread("done", run: "completed", endedAgo: 30),
            thread("run-old", updatedAgo: 50),
            thread("start", run: "queued"),
            thread("run-new", updatedAgo: 5),
            thread("input", input: true),
            thread("fail", run: "failed", endedAgo: 5),
            thread("approve", approvals: true),
        ], now: t0))
        XCTAssertEqual(content.title, "GOAT")
        XCTAssertEqual(content.subtitle, "Agent work in progress")
        XCTAssertEqual(content.updatedAt, t0)
        XCTAssertEqual(content.activeCount, 5) // approve, input, run-new, run-old, start
        XCTAssertEqual(content.activities.map(\.threadID), ["approve", "input", "fail", "run-new"])
        XCTAssertEqual(content.activities.map(\.status), ["Approval", "Input", "Failed", "Working"])
        XCTAssertEqual(content.activities.first?.modelTitle, "")
        XCTAssertNil(LocalAgentActivity.build(threads: [thread("x", run: "completed", endedAgo: 9_999)], now: t0))
    }

    func testDeepLinkUsesEncodeURIComponentRules() {
        XCTAssertEqual(
            LocalAgentActivity.deepLink(environmentID: "env 1/ü", threadID: "thr_1-a.b!~*'()"),
            "/threads/env%201%2F%C3%BC/thr_1-a.b!~*'()"
        )
    }

    func testStaleProjectionKeepsTerminalRows() throws {
        let content = try XCTUnwrap(LocalAgentActivity.build(threads: [
            thread("run"), thread("done", run: "completed", endedAgo: 1), thread("approve", approvals: true),
        ], now: t0))
        let stale = content.staleProjection()
        XCTAssertEqual(stale.activities.map(\.phase), [.stale, .stale, .completed])
        XCTAssertEqual(stale.activities.map(\.status), ["Out of date", "Out of date", "Done"])
        XCTAssertEqual(AgentActivityContent.staleHeaderStatus, "Out of date")
    }

    func testLiveActivityContentNeverCarriesApprovalTokens() throws {
        let content = try XCTUnwrap(LocalAgentActivity.build(threads: [thread("approve", approvals: true)], now: t0))
        let json = String(decoding: try JSONEncoder().encode(content), as: UTF8.self)
        XCTAssertFalse(json.contains("actionToken"))
        XCTAssertFalse(json.contains("approvalId"))
        XCTAssertFalse(json.contains("requestId"))
    }

    func testCollectorSkipsDisconnectedArchivedSideChatsAndParentRoutedApprovals() {
        let shells = [
            LocalActivityShell(environmentID: "on", id: "a", projectID: "p", title: "A", archivedAt: nil, sideChatOf: nil, hasPendingApprovals: false, hasPendingUserInput: false, latestRun: LocalActivityRun(status: "running", completedAt: nil), updatedAt: t0),
            LocalActivityShell(environmentID: "off", id: "b", projectID: "p", title: "B", archivedAt: nil, sideChatOf: nil, hasPendingApprovals: true, hasPendingUserInput: false, latestRun: nil, updatedAt: t0),
            LocalActivityShell(environmentID: "on", id: "c", projectID: "p", title: "C", archivedAt: t0, sideChatOf: nil, hasPendingApprovals: true, hasPendingUserInput: false, latestRun: nil, updatedAt: t0),
            LocalActivityShell(environmentID: "on", id: "d", projectID: "p", title: "D", archivedAt: nil, sideChatOf: "a", hasPendingApprovals: true, hasPendingUserInput: false, latestRun: nil, updatedAt: t0),
            LocalActivityShell(environmentID: "on", id: "e", projectID: "p", title: "E", archivedAt: nil, sideChatOf: nil, hasPendingApprovals: false, hasPendingUserInput: false, latestRun: nil, updatedAt: t0),
        ]
        let feed: [LocalDecisionFeedItem] = [
            LocalDecisionFeedItem(status: "open", routedTo: "person", pending: LocalDecisionPending(threadID: "a", requestID: "r1", hasApproval: true)),
            LocalDecisionFeedItem(status: "open", routedTo: "parent", pending: LocalDecisionPending(threadID: "a", requestID: "r2", hasApproval: true)),
            LocalDecisionFeedItem(status: "resolved", routedTo: nil, pending: LocalDecisionPending(threadID: "a", requestID: "r3", hasApproval: true)),
            LocalDecisionFeedItem(status: "open", routedTo: nil, pending: LocalDecisionPending(threadID: "a", requestID: "r4", hasApproval: false)),
            LocalDecisionFeedItem(status: "open", routedTo: nil, pending: nil),
        ]
        let input = LocalAgentActivityCollector.collect(
            shells: shells,
            connectedEnvironmentIDs: ["on"],
            projectTitle: { _, _ in "Project" },
            decisionFeed: { $0 == "on" ? feed : [] },
            liveActivitiesEnabled: true,
            now: t0
        )
        XCTAssertEqual(input.threads.map(\.threadID), ["a"])
        XCTAssertEqual(input.threads.first?.projectTitle, "Project")
        XCTAssertEqual(input.approvals, [LocalApprovalRef(environmentID: "on", threadID: "a", requestID: "r1")])
        XCTAssertEqual(input.liveActivitiesEnabled, true)
    }

    func testOperatingModeAndCardPolicy() throws {
        XCTAssertEqual(LiveActivityOperatingMode.resolve(enabled: false, supported: true, lowPowerMode: false), .disabled)
        XCTAssertEqual(LiveActivityOperatingMode.resolve(enabled: true, supported: false, lowPowerMode: true), .disabled)
        XCTAssertEqual(LiveActivityOperatingMode.resolve(enabled: true, supported: true, lowPowerMode: true), .lowPower)
        XCTAssertEqual(LiveActivityOperatingMode.resolve(enabled: true, supported: true, lowPowerMode: false), .standard)

        let running = try XCTUnwrap(LocalAgentActivity.build(threads: [thread("a")], now: t0))
        let doneOnly = try XCTUnwrap(LocalAgentActivity.build(threads: [thread("a", run: "completed", endedAgo: 1)], now: t0))
        func decide(_ content: AgentActivityContent?, _ preference: Bool?, supported: Bool = true, shown: Bool) -> LiveActivityCardDecision {
            LiveActivityCardPolicy.decide(content: content, preference: preference, supported: supported, cardShown: shown)
        }
        XCTAssertEqual(decide(running, nil, shown: false), LiveActivityCardDecision(action: .none, cardShown: false))
        XCTAssertEqual(decide(running, nil, shown: true), LiveActivityCardDecision(action: .none, cardShown: true))
        XCTAssertEqual(decide(running, false, shown: true), LiveActivityCardDecision(action: .end(.immediate), cardShown: false))
        XCTAssertEqual(decide(running, true, supported: false, shown: true), LiveActivityCardDecision(action: .end(.immediate), cardShown: false))
        XCTAssertEqual(decide(running, false, shown: false), LiveActivityCardDecision(action: .none, cardShown: false))
        XCTAssertEqual(decide(nil, true, shown: true), LiveActivityCardDecision(action: .end(.default), cardShown: false))
        XCTAssertEqual(decide(running, true, shown: false), LiveActivityCardDecision(action: .publish(running), cardShown: true))
        // A completed-only snapshot never starts a card, but updates one already shown.
        XCTAssertEqual(decide(doneOnly, true, shown: false), LiveActivityCardDecision(action: .none, cardShown: false))
        XCTAssertEqual(decide(doneOnly, true, shown: true), LiveActivityCardDecision(action: .publish(doneOnly), cardShown: true))
    }

    func testTimingConstants() {
        XCTAssertEqual(LiveActivityTiming.progressCoalesce, 2)
        XCTAssertEqual(LiveActivityTiming.lowPowerCoalesce, 5)
        XCTAssertEqual(LiveActivityTiming.defaultStaleAfter, 900)
        XCTAssertEqual(WatchSyncIntervals.minimum, 5)
        XCTAssertEqual(WatchSyncIntervals.lowPower, 15)
    }
}

// MARK: - Live Activity bridge (penLiveActivityBridge.ts)

@MainActor
private final class FakeLiveActivityDriver: LiveActivityDriving {
    var isSupported = true
    var ids: [String] = []
    /// Ended cards stay in currentActivityIDs until dismissEnded is awaited.
    var endedIDs: [String] = []
    var log: [String] = []
    var staleDates: [Date] = []

    func currentActivityIDs() -> [String] { ids + endedIDs }
    func dismissEnded() async {
        endedIDs.removeAll()
    }
    func start(_ content: AgentActivityContent, staleDate: Date) -> String? {
        ids.append("act-\(ids.count + 1)")
        staleDates.append(staleDate)
        log.append("start:\(content.activities.map(\.status).joined(separator: ","))")
        return ids.last
    }
    func update(_ id: String, content: AgentActivityContent, staleDate: Date) async {
        staleDates.append(staleDate)
        log.append("update:\(id):\(content.activities.map(\.status).joined(separator: ","))")
    }
    func end(_ id: String, policy: LiveActivityDismissalPolicy) async {
        ids.removeAll { $0 == id }
        log.append("end:\(id):\(policy)")
    }
}

@MainActor
final class Wave12DLiveActivityBridgeTests: XCTestCase {
    private var clock = t0

    private func content(_ threads: [LocalActivityThread]) -> AgentActivityContent {
        LocalAgentActivity.build(threads: threads, now: clock)!
    }

    func testFirstPublishStartsThenRoutineProgressCoalescesAndUrgentFlushesAtOnce() async {
        let driver = FakeLiveActivityDriver()
        let scheduler = ManualScheduler()
        let bridge = GoatLiveActivityBridge(driver: driver, scheduler: scheduler, now: { [unowned self] in self.clock }, isLowPowerMode: { false })
        await bridge.publish(content([thread("a", run: "queued")]))
        XCTAssertEqual(driver.log, ["start:Connecting"])
        XCTAssertEqual(driver.staleDates, [t0.addingTimeInterval(900)])

        clock = t0.addingTimeInterval(0.5)
        await bridge.publish(content([thread("a")]))
        XCTAssertEqual(driver.log.count, 1, "routine progress inside 2 s is queued")
        XCTAssertEqual(scheduler.entries.map(\.delay), [1.5])

        // Identical snapshot (only updatedAt moved) is deduplicated.
        clock = t0.addingTimeInterval(3)
        scheduler.fireAll()
        await bridge.flush()
        XCTAssertEqual(driver.log, ["start:Connecting", "update:act-1:Working"])
        await bridge.publish(content([thread("a")]))
        XCTAssertEqual(driver.log.count, 2)

        // Urgent approval inside the window flushes at once.
        clock = t0.addingTimeInterval(3.2)
        await bridge.publish(content([thread("a", approvals: true)]))
        XCTAssertEqual(driver.log.last, "update:act-1:Approval")
        XCTAssertEqual(driver.staleDates.last, t0.addingTimeInterval(3.2 + 900))
    }

    func testLowPowerWidensTheWindowAndClearEndsEveryCardImmediately() async {
        let driver = FakeLiveActivityDriver()
        let scheduler = ManualScheduler()
        let bridge = GoatLiveActivityBridge(driver: driver, scheduler: scheduler, now: { [unowned self] in self.clock }, isLowPowerMode: { true })
        await bridge.publish(content([thread("a", run: "queued")]))
        clock = t0.addingTimeInterval(1)
        await bridge.publish(content([thread("a")]))
        XCTAssertEqual(scheduler.entries.map(\.delay), [4])
        driver.ids.append("leftover")
        await bridge.clear()
        XCTAssertTrue(scheduler.entries.isEmpty)
        XCTAssertEqual(Array(driver.log.suffix(2)), ["end:act-1:immediate", "end:leftover:immediate"])
        await bridge.clear(.default)
    }

    func testDuplicateCardsAreEndedImmediatelyOnCommit() async {
        let driver = FakeLiveActivityDriver()
        driver.ids = ["old-1", "old-2"]
        let bridge = GoatLiveActivityBridge(driver: driver, scheduler: ManualScheduler(), now: { [unowned self] in self.clock }, isLowPowerMode: { false })
        await bridge.publish(content([thread("a")]))
        XCTAssertEqual(driver.log, ["end:old-2:immediate", "update:old-1:Working"])
    }

    func testBridgeNeverUpdatesAnEndedCard() async {
        let driver = FakeLiveActivityDriver()
        driver.endedIDs = ["ended-card"]
        let bridge = GoatLiveActivityBridge(
            driver: driver,
            scheduler: ManualScheduler(),
            now: { [unowned self] in self.clock },
            isLowPowerMode: { false }
        )
        await bridge.publish(content([thread("a")]))
        XCTAssertFalse(
            driver.log.contains { $0.hasPrefix("update:ended-card") },
            "an ended card must be dismissed before the bridge chooses an activity id"
        )
        XCTAssertEqual(driver.log, ["start:Working"])
        XCTAssertEqual(driver.endedIDs, [])
    }

    func testUrgentFlushRule() {
        XCTAssertTrue(GoatLiveActivityBridge.requiresImmediateFlush(content([thread("a", input: true)])))
        XCTAssertTrue(GoatLiveActivityBridge.requiresImmediateFlush(content([thread("a", run: "completed", endedAgo: 1)])))
        XCTAssertFalse(GoatLiveActivityBridge.requiresImmediateFlush(content([thread("a")])))
    }
}

// MARK: - Local agent activity coordinator (localAgentActivityRuntime.ts)

@MainActor
private final class StringLog {
    var items: [String] = []
}

@MainActor
private final class FakeCardSink: LiveActivityPublishing {
    var log: [String] = []
    func publish(_ content: AgentActivityContent) async { log.append("publish:\(content.activeCount)") }
    func clear(_ policy: LiveActivityDismissalPolicy) async { log.append("clear:\(policy)") }
    func flush() async { log.append("flush") }
}

@MainActor
final class Wave12DCoordinatorTests: XCTestCase {
    func testCardLifecycleAndWatchTokenGate() async throws {
        let sink = FakeCardSink()
        let responded = StringLog()
        var tokens = 0
        let coordinator = LocalAgentActivityCoordinator(
            liveActivity: sink,
            liveActivitySupported: { true },
            hasLiveActivity: { false },
            now: { t0 },
            newToken: { tokens += 1; return "tok-\(tokens)" },
            respondToApproval: { ref, decision in responded.items.append("\(ref.requestID):\(decision)") }
        )
        let working = LocalAgentActivityInput(threads: [thread("a")], approvals: [], liveActivitiesEnabled: nil)
        await coordinator.publish(working)
        XCTAssertEqual(sink.log, [])
        // Blind approval with missing shownText must NOT receive a Watch action token (VULN-7 P0-2).
        await coordinator.publish(LocalAgentActivityInput(
            threads: [thread("a", approvals: true)],
            approvals: [LocalApprovalRef(environmentID: "env-1", threadID: "a", requestID: "r-blind")],
            liveActivitiesEnabled: true
        ))
        XCTAssertNil(coordinator.lastWatchSnapshot?.items.first?.actionToken)

        await coordinator.publish(LocalAgentActivityInput(
            threads: [thread("a", approvals: true)],
            approvals: [LocalApprovalRef(environmentID: "env-1", threadID: "a", requestID: "r1", shownText: "Run command · make test")],
            liveActivitiesEnabled: true
        ))
        XCTAssertEqual(sink.log, ["publish:1", "publish:1"])
        XCTAssertEqual(coordinator.lastWatchSnapshot?.items.first?.actionToken, "tok-1")
        await coordinator.publish(LocalAgentActivityInput(threads: [], approvals: [], liveActivitiesEnabled: true))
        XCTAssertEqual(sink.log, ["publish:1", "publish:1", "clear:default"])
        await coordinator.appDidEnterBackground()
        XCTAssertEqual(sink.log.last, "flush")

        await coordinator.publish(LocalAgentActivityInput(
            threads: [thread("a", approvals: true)],
            approvals: [LocalApprovalRef(environmentID: "env-1", threadID: "a", requestID: "r9", shownText: "Run command · deploy")],
            liveActivitiesEnabled: false
        ))
        XCTAssertEqual(sink.log.last, "flush", "disabled preference never starts a card")
        let token = try XCTUnwrap(coordinator.lastWatchSnapshot?.items.first?.actionToken)
        try await coordinator.handleWatchDecision(
            WatchApprovalReply(
                approvalID: "r9", actionToken: token, decision: .deny, environmentID: "env-1", threadID: "a", nonce: "n", issuedAtMs: 1,
                shownTextHash: WatchApprovalSecurityPolicy.shownTextHash("Run command · deploy")
            )
        )
        XCTAssertEqual(responded.items, ["r9:decline"])
        do {
            try await coordinator.handleWatchDecision(
                WatchApprovalReply(approvalID: "r9", actionToken: "forged", decision: .approve, environmentID: "env-1", threadID: "a", nonce: "n", issuedAtMs: 1)
            )
            XCTFail("a forged token must be refused")
        } catch {}
        coordinator.stop()
        do {
            try await coordinator.handleWatchDecision(
                WatchApprovalReply(approvalID: "r9", actionToken: token, decision: .approve, environmentID: "env-1", threadID: "a", nonce: "n", issuedAtMs: 1)
            )
            XCTFail("a stopped coordinator answers nothing")
        } catch {}
        XCTAssertEqual(responded.items, ["r9:decline"])
    }
}
