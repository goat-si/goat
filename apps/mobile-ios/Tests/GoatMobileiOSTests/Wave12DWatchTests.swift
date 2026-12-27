import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Watch payload, sync and approvals (features/watch/*)

final class Wave12DWatchPayloadTests: XCTestCase {
    func testEncoderOrdersUrgentFirstWithStableTiesAndCapsAtEight() throws {
        let items = [
            item("run", .running), item("start", .starting), item("done", .completed), item("stale", .stale),
            item("fail", .failed), item("input", .waitingForInput), item("approve", .waitingForApproval, token: "tok"),
            item("x1", .running), item("x2", .running),
        ]
        let encoded = WatchApplicationContext.encode(WatchSnapshotInput(updatedAtMs: 1, activeCount: 7, pendingApprovalCount: 1, items: items))
        XCTAssertEqual(encoded.context.items.map(\.threadID), ["approve", "input", "fail", "run", "start", "x1", "x2", "done"])
        XCTAssertTrue(encoded.truncated)
        XCTAssertEqual(encoded.context.v, 1)
        XCTAssertEqual(encoded.byteLength, encoded.json.utf8.count)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(encoded.json.utf8)) as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["v", "updatedAtMs", "activeCount", "pendingApprovalCount", "truncated", "items"])
        let first = try XCTUnwrap((object["items"] as? [[String: Any]])?.first)
        XCTAssertEqual(first["phase"] as? String, "waiting_for_approval")
        XCTAssertEqual(first["approvalId"] as? String, "req-approve")
        XCTAssertEqual(first["actionToken"] as? String, "tok")
        XCTAssertEqual(first["environmentId"] as? String, "env-1")
        XCTAssertFalse(encoded.json.contains("\\/"), "slashes are not escaped, like JSON.stringify")
    }

    func testEncoderFitsFourKilobytesWithMultiByteTitles() {
        let long = String(repeating: "한글🙂", count: 200)
        let items = (0..<8).map { item("t\($0)", .running, title: long) }
        let encoded = WatchApplicationContext.encode(WatchSnapshotInput(updatedAtMs: 1_800_000_000_000, activeCount: 8, pendingApprovalCount: 0, items: items))
        XCTAssertLessThanOrEqual(encoded.byteLength, WatchApplicationContext.maxBytes)
        XCTAssertTrue(encoded.truncated)
        XCTAssertEqual(encoded.context.items.count, 8)
        for row in encoded.context.items {
            XCTAssertTrue(row.title.hasSuffix("..."))
            XCTAssertLessThanOrEqual(row.title.utf8.count, 96)
            XCTAssertFalse(row.title.unicodeScalars.contains { $0.properties.generalCategory == .surrogate })
        }
        let small = WatchApplicationContext.encode(WatchSnapshotInput(updatedAtMs: 1, activeCount: 1, pendingApprovalCount: 0, items: [item("a", .running)]))
        XCTAssertFalse(small.truncated)
    }

    func testClampUTF8() {
        XCTAssertEqual(WatchApplicationContext.clampUTF8("hello", maxBytes: 5).text, "hello")
        XCTAssertEqual(WatchApplicationContext.clampUTF8("hello!", maxBytes: 5).text, "he...")
        XCTAssertEqual(WatchApplicationContext.clampUTF8("hello!", maxBytes: 3).text, "")
        XCTAssertEqual(WatchApplicationContext.clampUTF8("🙂🙂", maxBytes: 6).text, "...")
        XCTAssertEqual(WatchApplicationContext.clampUTF8("🙂🙂", maxBytes: 7).text, "🙂...")
        XCTAssertEqual(WatchApplicationContext.clampUTF8("🙂🙂🙂", maxBytes: 8).text, "🙂...")
        XCTAssertTrue(WatchApplicationContext.clampUTF8("hello!", maxBytes: 5).clipped)
    }

    func testWatchSnapshotAttachesIssuedTokensOnlyToApprovalRows() throws {
        let content = try XCTUnwrap(LocalAgentActivity.build(threads: [thread("approve", approvals: true), thread("run")], now: t0))
        var issuer = WatchApprovalTokenIssuer()
        var counter = 0
        let sampleText = "Run a command · make"
        let actions = issuer.reissue([LocalApprovalRef(environmentID: "env-1", threadID: "approve", requestID: "req-1", shownText: sampleText)]) {
            counter += 1; return "token-\(counter)"
        }
        let snapshot = LocalAgentActivity.watchSnapshot(activity: content, approvals: actions, now: t0)
        XCTAssertEqual(snapshot.items.map(\.actionToken), ["token-1", nil])
        XCTAssertEqual(snapshot.items.map(\.approvalID), ["req-1", nil])
        XCTAssertEqual(snapshot.pendingApprovalCount, 1)
        XCTAssertEqual(snapshot.activeCount, 2)
        XCTAssertEqual(snapshot.updatedAtMs, Int64(t0.timeIntervalSince1970 * 1000))
        let empty = LocalAgentActivity.watchSnapshot(activity: nil, approvals: [], now: t0)
        XCTAssertEqual(empty.items, [])
        XCTAssertEqual(empty.activeCount, 0)
    }

    func testTokenIssuerReusesCapsAndValidatesReplies() {
        var issuer = WatchApprovalTokenIssuer()
        var counter = 0
        let next = { () -> String in counter += 1; return "tok-\(counter)" }
        let sampleText = "Run a command · make"
        let sampleHash = WatchApprovalSecurityPolicy.shownTextHash(sampleText)
        let ref = LocalApprovalRef(environmentID: "e", threadID: "t", requestID: "r", shownText: sampleText)
        let first = issuer.reissue([ref, ref], newToken: next)
        XCTAssertEqual(first.map(\.actionToken), ["tok-1"])
        XCTAssertEqual(issuer.reissue([ref], newToken: next).map(\.actionToken), ["tok-1"])
        let moved = LocalApprovalRef(environmentID: "e", threadID: "t2", requestID: "r", shownText: sampleText)
        XCTAssertEqual(issuer.reissue([moved], newToken: next).map(\.actionToken), ["tok-2"])
        let many = (0..<40).map { LocalApprovalRef(environmentID: "e", threadID: "t", requestID: "r\($0)", shownText: sampleText) }
        XCTAssertEqual(issuer.reissue(many, newToken: next).count, WatchApprovalTokenIssuer.maxApprovals)
        XCTAssertEqual(WatchApprovalTokenIssuer.maxApprovals, 32)

        let token = issuer.reissue([ref], newToken: next)[0].actionToken
        let good = WatchApprovalReply(approvalID: "r", actionToken: token, decision: .approve, environmentID: "e", threadID: "t", nonce: "n", issuedAtMs: 1, shownTextHash: sampleHash)
        XCTAssertEqual(issuer.action(matching: good)?.requestID, "r")
        let wrongThread = WatchApprovalReply(approvalID: "r", actionToken: token, decision: .approve, environmentID: "e", threadID: "x", nonce: "n", issuedAtMs: 1, shownTextHash: sampleHash)
        XCTAssertNil(issuer.action(matching: wrongThread))
        let unknown = WatchApprovalReply(approvalID: "r", actionToken: "forged", decision: .deny, environmentID: "e", threadID: "t", nonce: "n", issuedAtMs: 1)
        XCTAssertNil(issuer.action(matching: unknown))
        XCTAssertEqual(WatchApprovalDecision.approve.hostDecision, "accept")
        XCTAssertEqual(WatchApprovalDecision.deny.hostDecision, "decline")
    }

    func testReplyDecoding() {
        let valid: [String: Any] = [
            "v": "1", "approvalId": " a ", "actionToken": "t", "decision": "deny",
            "environmentId": "e", "threadId": "th", "nonce": "n", "issuedAtMs": 5,
        ]
        let decoded = WatchApprovalReply.decode(valid)
        XCTAssertEqual(decoded?.approvalID, "a")
        XCTAssertEqual(decoded?.decision, .deny)
        var bad = valid; bad["decision"] = "maybe"
        XCTAssertNil(WatchApprovalReply.decode(bad))
        bad = valid; bad["nonce"] = "   "
        XCTAssertNil(WatchApprovalReply.decode(bad))
        bad = valid; bad["actionToken"] = String(repeating: "x", count: 257)
        XCTAssertNil(WatchApprovalReply.decode(bad))
        bad = valid; bad["issuedAtMs"] = 0
        XCTAssertNil(WatchApprovalReply.decode(bad))
        bad = valid; bad["v"] = 2
        XCTAssertNil(WatchApprovalReply.decode(bad))
        XCTAssertNil(WatchApprovalReply.decode(["not", "a", "record"]))
        XCTAssertNil(WatchApprovalReply.decode(nil))
    }
}

private actor DecisionRecorder {
    var calls: [String] = []
    var failNext = false
    var closeNext = false
    var gate: CheckedContinuation<Void, Never>?
    var holdNext = false
    var heldWaiter: CheckedContinuation<Void, Never>?

    func record(_ reply: WatchApprovalReply) async throws {
        calls.append(reply.actionToken)
        if holdNext {
            holdNext = false
            heldWaiter?.resume()
            heldWaiter = nil
            await withCheckedContinuation { gate = $0 }
        }
        if failNext { failNext = false; throw URLError(.timedOut) }
        if closeNext { closeNext = false; throw WatchApprovalClosedError() }
    }
    func setFailNext() { failNext = true }
    func setCloseNext() { closeNext = true }
    func setHoldNext() { holdNext = true }
    func waitUntilHeld() async {
        if gate != nil { return }
        await withCheckedContinuation { heldWaiter = $0 }
    }
    func release() { gate?.resume(); gate = nil }
}

final class Wave12DWatchApprovalTests: XCTestCase {
    private static func payload(_ token: String, issuedAtMs: Int64 = 1_000_000) -> WatchIncomingReply {
        WatchIncomingReply(payload: [
            "v": 1, "approvalId": "req", "actionToken": token, "decision": "approve",
            "environmentId": "e", "threadId": "t", "nonce": "n-\(token)", "issuedAtMs": issuedAtMs,
            "shownTextHash": WatchApprovalSecurityPolicy.shownTextHash("Run a command · make"),
        ])
    }

    func testAppliedOnceThenDuplicateFailedRetriesClosedIsFinal() async {
        let recorder = DecisionRecorder()
        let handler = WatchApprovalReplyHandler(now: { 1_000_000 }) { try await recorder.record($0) }
        let first = await handler.handleReply(Self.payload("a"))
        XCTAssertEqual(first, .applied(approvalID: "req", decision: .approve))
        let again = await handler.handleReply(Self.payload("a"))
        XCTAssertEqual(again, .duplicate(approvalID: "req"))
        let applied = await handler.hasApplied("a")
        XCTAssertTrue(applied)

        await recorder.setFailNext()
        let failed = await handler.handleReply(Self.payload("b"))
        guard case .failed(let approvalID, _) = failed else { return XCTFail("expected failed, got \(failed)") }
        XCTAssertEqual(approvalID, "req")
        let retried = await handler.handleReply(Self.payload("b"))
        XCTAssertEqual(retried, .applied(approvalID: "req", decision: .approve))

        await recorder.setCloseNext()
        let closed = await handler.handleReply(Self.payload("c"))
        XCTAssertEqual(closed, .closed(approvalID: "req"))
        let redelivered = await handler.handleReply(Self.payload("c"))
        XCTAssertEqual(redelivered, .duplicate(approvalID: "req"))
        let calls = await recorder.calls
        XCTAssertEqual(calls, ["a", "b", "b", "c"])

        XCTAssertTrue(WatchApprovalReplyOutcome.applied(approvalID: "r", decision: .deny).acknowledgesAccepted)
        XCTAssertTrue(WatchApprovalReplyOutcome.duplicate(approvalID: "r").acknowledgesAccepted)
        XCTAssertTrue(WatchApprovalReplyOutcome.closed(approvalID: "r").acknowledgesAccepted)
        XCTAssertFalse(WatchApprovalReplyOutcome.rejectedExpired(approvalID: "r").acknowledgesAccepted)
        XCTAssertFalse(WatchApprovalReplyOutcome.failed(approvalID: "r", message: "x").acknowledgesAccepted)
        XCTAssertEqual(WatchApprovalReplyOutcome.closed(approvalID: "r").status, "closed")
        XCTAssertEqual(WatchApprovalReplyOutcome.rejectedInvalid(reason: "x").status, "rejected_invalid")
    }

    func testExpiryAndInvalidPayloads() async {
        let handler = WatchApprovalReplyHandler(now: { 1_000_000 }) { _ in }
        let old = await handler.handleReply(Self.payload("old", issuedAtMs: 1_000_000 - 600_001))
        XCTAssertEqual(old, .rejectedExpired(approvalID: "req"))
        let future = await handler.handleReply(Self.payload("future", issuedAtMs: 1_000_000 + 60_001))
        XCTAssertEqual(future, .rejectedExpired(approvalID: "req"))
        let edge = await handler.handleReply(Self.payload("edge", issuedAtMs: 1_000_000 - 600_000))
        XCTAssertEqual(edge, .applied(approvalID: "req", decision: .approve))
        let invalid = await handler.handleReply(WatchIncomingReply(payload: ["v": 1]))
        XCTAssertEqual(invalid, .rejectedInvalid(reason: "malformed_watch_approval_reply"))
    }

    func testConcurrentDeliveriesExecuteOnce() async {
        let recorder = DecisionRecorder()
        await recorder.setHoldNext()
        let handler = WatchApprovalReplyHandler(now: { 1_000_000 }) { try await recorder.record($0) }
        async let first = handler.handleReply(Self.payload("same"))
        await recorder.waitUntilHeld()
        async let second = handler.handleReply(Self.payload("same"))
        await Task.yield()
        await recorder.release()
        let outcomes = await [first, second]
        XCTAssertEqual(outcomes.filter { $0 == .applied(approvalID: "req", decision: .approve) }.count, 1)
        XCTAssertEqual(outcomes.filter { $0 == .duplicate(approvalID: "req") }.count, 1)
        let calls = await recorder.calls
        XCTAssertEqual(calls, ["same"])
    }

    func testTrackedTokensEvictOldestInsertWithoutRefresh() async {
        let handler = WatchApprovalReplyHandler(now: { 1_000_000 }, maxTrackedTokens: 2) { _ in }
        for index in 0..<17 { _ = await handler.handleReply(Self.payload("t\(index)")) }
        let firstEvicted = await handler.hasApplied("t0")
        let lastKept = await handler.hasApplied("t16")
        let secondKept = await handler.hasApplied("t1")
        XCTAssertFalse(firstEvicted, "floor is 16 tracked tokens")
        XCTAssertTrue(lastKept)
        XCTAssertTrue(secondKept)
    }
}

@MainActor
private final class FakeWatchDriver: WatchSessionDriving {
    var isSupported = true
    var state = WatchSessionState(supported: true, paired: true, watchAppInstalled: true)
    var pushed: [String] = []
    var acks: [String] = []
    var listener: (@MainActor (WatchIncomingReply) -> Void)?
    private(set) var invalidateCount = 0
    private var invalidated = false

    func sessionState() async -> WatchSessionState { state }
    func updateApplicationContext(_ json: String) async -> Bool { pushed.append(json); return true }
    func setApprovalReplyListener(_ listener: (@MainActor (WatchIncomingReply) -> Void)?) {
        guard !invalidated else {
            self.listener = nil
            return
        }
        self.listener = listener
    }
    func acknowledgeApprovalReply(replyID: String, accepted: Bool, status: String) async {
        acks.append("\(replyID):\(accepted):\(status)")
    }
    func invalidate() {
        invalidateCount += 1
        invalidated = true
        listener = nil
    }
}

@MainActor
final class Wave12DWatchSyncTests: XCTestCase {
    private var clock = t0

    func testRoutineThrottleQueuesTrailingUrgentPushesNowDuplicatesSkip() async {
        let driver = FakeWatchDriver()
        let scheduler = ManualScheduler()
        let bridge = GoatWatchCompanionBridge(driver: driver, scheduler: scheduler, now: { [unowned self] in self.clock }, isLowPowerMode: { false })
        let running = WatchSnapshotInput(updatedAtMs: 1, activeCount: 1, pendingApprovalCount: 0, items: [item("a", .running)])
        let completed = WatchSnapshotInput(updatedAtMs: 2, activeCount: 0, pendingApprovalCount: 0, items: [item("a", .completed)])
        let approval = WatchSnapshotInput(updatedAtMs: 3, activeCount: 1, pendingApprovalCount: 1, items: [item("a", .waitingForApproval, token: "t")])

        let sent = await bridge.syncSnapshot(running)
        XCTAssertTrue(sent)
        clock = t0.addingTimeInterval(1)
        let queued = await bridge.syncSnapshot(completed)
        XCTAssertFalse(queued, "completed is not urgent for the Watch")
        XCTAssertEqual(scheduler.entries.map(\.delay), [4])
        let urgent = await bridge.syncSnapshot(approval)
        XCTAssertTrue(urgent)
        XCTAssertTrue(scheduler.entries.isEmpty)
        XCTAssertEqual(driver.pushed.count, 2)
        clock = t0.addingTimeInterval(20)
        let duplicate = await bridge.syncSnapshot(approval)
        XCTAssertFalse(duplicate)
        XCTAssertEqual(driver.pushed.count, 2)
    }

    func testLowPowerWindowTrailingPushAndUnpairedSession() async {
        let driver = FakeWatchDriver()
        let scheduler = ManualScheduler()
        let bridge = GoatWatchCompanionBridge(driver: driver, scheduler: scheduler, now: { [unowned self] in self.clock }, isLowPowerMode: { true })
        _ = await bridge.syncSnapshot(WatchSnapshotInput(updatedAtMs: 1, activeCount: 1, pendingApprovalCount: 0, items: [item("a", .running)]))
        clock = t0.addingTimeInterval(2)
        _ = await bridge.syncSnapshot(WatchSnapshotInput(updatedAtMs: 2, activeCount: 1, pendingApprovalCount: 0, items: [item("a", .starting)]))
        XCTAssertEqual(scheduler.entries.map(\.delay), [13])
        scheduler.fireAll()
        await bridge.waitForPendingPushes()
        XCTAssertEqual(driver.pushed.count, 2)

        driver.state = WatchSessionState(supported: true, paired: false, watchAppInstalled: true)
        clock = t0.addingTimeInterval(100)
        let sent = await bridge.syncSnapshot(WatchSnapshotInput(updatedAtMs: 3, activeCount: 0, pendingApprovalCount: 1, items: []))
        XCTAssertFalse(sent)
    }

    func testListenerAcknowledgesOutcomes() async {
        let driver = FakeWatchDriver()
        let bridge = GoatWatchCompanionBridge(driver: driver, scheduler: ManualScheduler(), now: { [unowned self] in self.clock }, isLowPowerMode: { false })
        let handler = WatchApprovalReplyHandler(now: { Int64(t0.timeIntervalSince1970 * 1000) }) { _ in }
        var outcomes: [WatchApprovalReplyOutcome] = []
        bridge.startListening(handler: handler) { outcomes.append($0) }
        var reply: [String: Any] = [
            "v": 1, "approvalId": "req", "actionToken": "tok", "decision": "approve", "environmentId": "e",
            "threadId": "t", "nonce": "n", "issuedAtMs": Int64(t0.timeIntervalSince1970 * 1000), "replyId": "r1",
            "shownTextHash": WatchApprovalSecurityPolicy.shownTextHash("Run a command · make"),
        ]
        driver.listener?(WatchIncomingReply(payload: reply))
        await bridge.waitForPendingReplies()
        reply["replyId"] = "r2"
        reply["issuedAtMs"] = 1
        driver.listener?(WatchIncomingReply(payload: reply))
        await bridge.waitForPendingReplies()
        XCTAssertEqual(driver.acks, ["r1:true:applied", "r2:false:rejected_expired"])
        XCTAssertEqual(outcomes.count, 2)
        bridge.dispose()
        XCTAssertNil(driver.listener)
    }

    func testDisposeClearsListenerWithoutInvalidatingDriver() {
        let driver = FakeWatchDriver()
        let bridge = GoatWatchCompanionBridge(
            driver: driver,
            scheduler: ManualScheduler(),
            now: { [unowned self] in self.clock },
            isLowPowerMode: { false }
        )
        let handler = WatchApprovalReplyHandler(now: { Int64(t0.timeIntervalSince1970 * 1000) }) { _ in }
        bridge.startListening(handler: handler) { _ in }
        bridge.dispose()
        XCTAssertEqual(driver.invalidateCount, 0)
        XCTAssertNil(driver.listener)
    }
}

@MainActor
private final class WatchDecisionLog {
    var items: [String] = []
}

@MainActor
private final class WatchCoordinatorCardSink: LiveActivityPublishing {
    func publish(_ content: AgentActivityContent) async {}
    func clear(_ policy: LiveActivityDismissalPolicy) async {}
    func flush() async {}
}

@MainActor
final class Wave12DWatchCoordinatorSubscriptionTests: XCTestCase {
    func testIssuedReplyReachesApprovalAndForgedTokenFailsAndStopClearsListener() async throws {
        let driver = FakeWatchDriver()
        let bridge = GoatWatchCompanionBridge(
            driver: driver,
            scheduler: ManualScheduler(),
            now: { t0 },
            isLowPowerMode: { false }
        )
        let responded = WatchDecisionLog()
        var tokens = 0
        let coordinator = LocalAgentActivityCoordinator(
            liveActivity: WatchCoordinatorCardSink(),
            watch: bridge,
            liveActivitySupported: { true },
            hasLiveActivity: { false },
            now: { t0 },
            newToken: { tokens += 1; return "tok-\(tokens)" },
            respondToApproval: { ref, decision in
                responded.items.append("\(ref.requestID):\(decision)")
            }
        )
        XCTAssertNotNil(driver.listener, "the coordinator subscribes when it is given a watch bridge")
        let sampleText = "Run a command · make"
        let sampleHash = WatchApprovalSecurityPolicy.shownTextHash(sampleText)
        await coordinator.publish(
            LocalAgentActivityInput(
                threads: [thread("a", approvals: true)],
                approvals: [LocalApprovalRef(environmentID: "env-1", threadID: "a", requestID: "r1", shownText: sampleText)],
                liveActivitiesEnabled: true
            )
        )
        let token = try XCTUnwrap(coordinator.lastWatchSnapshot?.items.first?.actionToken)
        let issuedAt = Int64(t0.timeIntervalSince1970 * 1000)
        func deliver(_ actionToken: String, replyID: String) {
            driver.listener?(WatchIncomingReply(payload: [
                "v": 1,
                "approvalId": "r1",
                "actionToken": actionToken,
                "decision": "approve",
                "environmentId": "env-1",
                "threadId": "a",
                "nonce": "n-\(replyID)",
                "issuedAtMs": issuedAt,
                "shownTextHash": sampleHash,
                "replyId": replyID,
            ]))
        }
        deliver(token, replyID: "r-ok")
        await bridge.waitForPendingReplies()
        XCTAssertEqual(responded.items, ["r1:accept"])
        XCTAssertEqual(driver.acks, ["r-ok:true:applied"])

        deliver("forged", replyID: "r-bad")
        await bridge.waitForPendingReplies()
        XCTAssertEqual(responded.items, ["r1:accept"])
        XCTAssertEqual(driver.acks, ["r-ok:true:applied", "r-bad:false:failed"])

        coordinator.stop()
        XCTAssertNil(driver.listener)
    }

    func testSecondCoordinatorReceivesApprovalReplyAfterFirstStop() async throws {
        let driver = FakeWatchDriver()
        let responded = WatchDecisionLog()
        var tokens = 0
        func makeBridge() -> GoatWatchCompanionBridge {
            GoatWatchCompanionBridge(
                driver: driver,
                scheduler: ManualScheduler(),
                now: { t0 },
                isLowPowerMode: { false }
            )
        }
        func makeCoordinator(_ watch: GoatWatchCompanionBridge) -> LocalAgentActivityCoordinator {
            LocalAgentActivityCoordinator(
                liveActivity: WatchCoordinatorCardSink(),
                watch: watch,
                liveActivitySupported: { true },
                hasLiveActivity: { false },
                now: { t0 },
                newToken: { tokens += 1; return "tok-\(tokens)" },
                respondToApproval: { ref, decision in
                    responded.items.append("\(ref.requestID):\(decision)")
                }
            )
        }
        makeCoordinator(makeBridge()).stop()
        let secondBridge = makeBridge()
        let second = makeCoordinator(secondBridge)
        XCTAssertNotNil(driver.listener, "a later coordinator installs the listener again")
        let sampleText = "Run a command · make"
        await second.publish(
            LocalAgentActivityInput(
                threads: [thread("a", approvals: true)],
                approvals: [LocalApprovalRef(environmentID: "env-1", threadID: "a", requestID: "r1", shownText: sampleText)],
                liveActivitiesEnabled: true
            )
        )
        let token = try XCTUnwrap(second.lastWatchSnapshot?.items.first?.actionToken)
        driver.listener?(WatchIncomingReply(payload: [
            "v": 1,
            "approvalId": "r1",
            "actionToken": token,
            "decision": "approve",
            "environmentId": "env-1",
            "threadId": "a",
            "nonce": "n-next",
            "issuedAtMs": Int64(t0.timeIntervalSince1970 * 1000),
            "shownTextHash": WatchApprovalSecurityPolicy.shownTextHash(sampleText),
            "replyId": "r-next",
        ]))
        await secondBridge.waitForPendingReplies()
        XCTAssertEqual(responded.items, ["r1:accept"])
        XCTAssertEqual(driver.acks, ["r-next:true:applied"])
    }
}

@MainActor
final class Wave12DWatchReplyMailboxTests: XCTestCase {
    private final class ReplyLog: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [[String: Any]] = []
        func add(_ payload: [String: Any]) {
            lock.lock()
            items.append(payload)
            lock.unlock()
        }
        var all: [[String: Any]] {
            lock.lock()
            defer { lock.unlock() }
            return items
        }
    }

    private final class TimeoutBox: @unchecked Sendable {
        private let lock = NSLock()
        private var item: DispatchWorkItem?
        func store(_ item: DispatchWorkItem) {
            lock.lock()
            self.item = item
            lock.unlock()
        }
        var isCancelled: Bool {
            lock.lock()
            defer { lock.unlock() }
            return item?.isCancelled ?? false
        }
    }

    func testBuffersUserInfoUntilListenerThenFlushesInOrderAndDropsOldest() {
        let mailbox = WatchApprovalReplyMailbox()
        func userInfo(_ n: Int) -> [String: Any] { ["n": n] }
        mailbox.receiveUserInfo(userInfo(0))
        for n in 1...WatchApprovalReplyMailbox.maxBufferedUserInfoReplies {
            mailbox.receiveUserInfo(userInfo(n))
        }
        XCTAssertEqual(mailbox.bufferedCount, WatchApprovalReplyMailbox.maxBufferedUserInfoReplies)
        var flushed: [Int] = []
        mailbox.setListener { reply in
            flushed.append(reply.payload["n"] as! Int)
        }
        XCTAssertEqual(flushed, Array(1...WatchApprovalReplyMailbox.maxBufferedUserInfoReplies))
        XCTAssertEqual(mailbox.bufferedCount, 0)
        mailbox.receiveUserInfo(userInfo(99))
        XCTAssertEqual(flushed, Array(1...WatchApprovalReplyMailbox.maxBufferedUserInfoReplies) + [99])
        XCTAssertEqual(mailbox.bufferedCount, 0)
    }

    func testInteractiveWithoutListenerIsRetryable() {
        let mailbox = WatchApprovalReplyMailbox()
        let answers = ReplyLog()
        mailbox.receiveInteractive(
            ["approvalId": "a", "actionToken": "t"] as [String: Any],
            reply: { answers.add($0) },
            makeTimeout: { _ in DispatchWorkItem {} },
            arm: { _ in }
        )
        XCTAssertEqual(answers.all.count, 1)
        XCTAssertEqual(answers.all[0]["accepted"] as? Bool, false)
        XCTAssertEqual(answers.all[0]["status"] as? String, "no_listener")
        XCTAssertEqual(answers.all[0]["retryable"] as? Bool, true)
        XCTAssertEqual(mailbox.bufferedCount, 0)
    }

    func testInvalidateAndDeinitAnswerPendingSendMessageAndCancelTimeout() {
        let mailbox = WatchApprovalReplyMailbox()
        var delivered = [String: Any]()
        mailbox.setListener { delivered = $0.payload }
        let answers = ReplyLog()
        let timeout = TimeoutBox()
        mailbox.receiveInteractive(
            ["approvalId": "a", "actionToken": "t"] as [String: Any],
            reply: { answers.add($0) },
            makeTimeout: { _ in
                let item = DispatchWorkItem {}
                timeout.store(item)
                return item
            },
            arm: { _ in }
        )
        let replyID = delivered["replyId"] as? String
        XCTAssertNotNil(replyID)
        mailbox.invalidate()
        XCTAssertEqual(answers.all.count, 1)
        XCTAssertEqual(answers.all[0]["accepted"] as? Bool, false)
        XCTAssertEqual(answers.all[0]["status"] as? String, "module_destroyed")
        XCTAssertEqual(answers.all[0]["retryable"] as? Bool, true)
        XCTAssertTrue(timeout.isCancelled)
        XCTAssertFalse(mailbox.acknowledge(replyID: replyID ?? "", accepted: true, status: "applied"))
        XCTAssertEqual(answers.all.count, 1)

        let destroyed = ReplyLog()
        do {
            let dying = WatchApprovalReplyMailbox()
            dying.setListener { _ in }
            dying.receiveInteractive(
                ["approvalId": "a", "actionToken": "t"] as [String: Any],
                reply: { destroyed.add($0) },
                makeTimeout: { _ in DispatchWorkItem {} },
                arm: { _ in }
            )
        }
        XCTAssertEqual(destroyed.all.first?["status"] as? String, "module_destroyed")
        XCTAssertEqual(destroyed.all.first?["retryable"] as? Bool, true)
    }

    func testNilListenerBuffersUserInfoForTheNextListenerInOrder() {
        let mailbox = WatchApprovalReplyMailbox()
        var seen: [Int] = []
        mailbox.setListener { seen.append($0.payload["n"] as! Int) }
        mailbox.setListener(nil)
        mailbox.receiveUserInfo(["n": 1])
        mailbox.receiveUserInfo(["n": 2])
        XCTAssertEqual(seen, [])
        XCTAssertEqual(mailbox.bufferedCount, 2)
        mailbox.setListener { seen.append($0.payload["n"] as! Int) }
        XCTAssertEqual(seen, [1, 2])
        XCTAssertEqual(mailbox.bufferedCount, 0)
    }
}
