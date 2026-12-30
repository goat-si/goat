import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Live Activity (localAgentActivity.ts, penLiveActivityBridge.ts, localAgentActivityRuntime.ts)

final class Wave12DLiveActivityModelTests: XCTestCase {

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
