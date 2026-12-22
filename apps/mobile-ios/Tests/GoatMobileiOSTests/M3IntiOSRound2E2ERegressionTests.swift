import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Failing-first regression suite for iOS #6568 E2E Round 2 findings (P1, P2, P4, P5).
final class M3IntiOSRound2E2ERegressionTests: XCTestCase {

    private func buildSamplePenQrV2Base64URL() -> String {
        let expiresAt = UInt32(Date().timeIntervalSince1970) + 600
        let relay = "wss://158-180-76-7.sslip.io"
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: 0x41, count: 16))
        bytes.append(contentsOf: Array(repeating: 0x42, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x43, count: 32))
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1)
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: [100, 64, 1, 9])
        bytes.append(UInt8((47021 >> 8) & 0xFF))
        bytes.append(UInt8(47021 & 0xFF))
        return PairingLinkParser.encodeBase64URL(Data(bytes))
    }

    func testP1ConnectionPromotesOnlineAndEmitsWorkspaceNotificationAndSubscribesProjects() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-demo-mac","label":"Demo Mac"}"#
            )
        }
        bridge.rpcResponder = { method, _ in
            if method == "list_bots" {
                return (true, #"{"bots":[{"id":"goat","name":"GOAT Bot","status":"idle"}]}"#, nil)
            }
            return (true, "{}", nil)
        }

        let counter = LockedCounter()
        let observer = NotificationCenter.default.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
            counter.increment()
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        // Notices are merged over a short window, so wait for the first one.
        await waitUntilPolled("Socket connect must post .goatLiveWorkspaceDidChange so WorkspaceViewModel refreshes to .online") {
            counter.value > 0
        }
        // Phones may not call `list_bots` for the paired host; its bots arrive on `subscribe_cards`.
        bridge.emitInboundFrame(
            environmentID: "env-demo-mac",
            socketID: bridge.openedSockets[0].socketID,
            rawJSON: #"{"type":"bot_changed","bot":{"botId":"goat","name":"GOAT Bot","role":"main","purpose":"Helper"}}"#
        )

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.count, 1)
        XCTAssertEqual(snap.machines[0].status, .online)
        XCTAssertEqual(snap.bots.count, 1)
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_projects" }))
    }

    func testP2NullNeedsYouIsIdleAndProjectUUIDResolvesToProjectTitle() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-demo-mac","label":"Demo Mac"}"#
            )
        }
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // Exact wire shape from goat2-contracts ThreadCard: explicit `"needsYou": null` and UUID `projectId`.
        let cardJSON = """
        {"type":"card_changed","subId":"s1","card":{"id":"thr-seed-1","kind":"user","title":"Fix flaky pairing retry","projectId":"c3ef3780-1111-4444-8888-abcdef012345","effectiveCwd":"/tmp/goat-mobile-demo","status":"idle","needsYou":null,"openAsks":0,"latestAnswerExcerpt":"Done.","updatedAt":"2026-12-19T02:48:30Z"}}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: cardJSON)

        let beforeProjects = try await client.loadWorkspaceSnapshot()
        let threadBefore = try XCTUnwrap(beforeProjects.threads.first(where: { $0.id == "env-demo-mac::thr-seed-1" }))
        XCTAssertEqual(threadBefore.runState, .idle, "Explicit JSON null needsYou must NOT mark thread as .needsApproval")
        XCTAssertEqual(threadBefore.status, .ready)
        XCTAssertNil(threadBefore.projectTitle, "#6659: projectTitle stays nil until projects frame joins")
        XCTAssertEqual(threadBefore.projectWorkspaceRoot, "/tmp/goat-mobile-demo", "#6659: workspaceRoot carries card folder")
        XCTAssertFalse(LiveGoatCoreClientFrames.looksLikeUUID(threadBefore.projectName), "Must never leak raw project UUID")

        // Now deliver HostFrame::Projects with authoritative title.
        let projectsJSON = """
        {"type":"projects","subId":"sp1","projects":[{"id":"c3ef3780-1111-4444-8888-abcdef012345","title":"goat-mobile-demo-title","workspaceRoot":"/tmp/goat-mobile-demo"}]}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: projectsJSON)

        let afterProjects = try await client.loadWorkspaceSnapshot()
        let threadAfter = try XCTUnwrap(afterProjects.threads.first(where: { $0.id == "env-demo-mac::thr-seed-1" }))
        XCTAssertEqual(threadAfter.projectTitle, "goat-mobile-demo-title")
        XCTAssertEqual(threadAfter.projectName, "goat-mobile-demo-title")
    }

    func testP4SendMessageAcksOutboxUsesServerInputIDAndLiveThreadEventNotifies() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-demo-mac","label":"Demo Mac"}"#
            )
        }
        bridge.rpcResponder = { method, _ in
            if method == "send_input" {
                return (true, #"{"inputId":"in-server-99","threadId":"thr-1"}"#, nil)
            }
            if method == "read_page" {
                return (true, #"{"lines":[{"v":1,"seq":1,"at":"2026-12-19T02:48:01Z","type":"input.accepted","inputId":"in-server-99","text":"Native E2E check"},{"v":1,"seq":2,"at":"2026-12-19T02:48:01Z","type":"item.completed","item":{"id":"it-u","type":"user_message","text":"Native E2E check"}},{"v":1,"seq":3,"at":"2026-12-19T02:48:02Z","type":"item.completed","item":{"id":"it-reply","type":"assistant_message","text":"Replay confirmed.","streaming":false}}]}"#, nil)
            }
            return (true, "{}", nil)
        }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        let sent = try await client.sendMessage(threadID: "env-demo-mac::thr-1", text: "Native E2E check", attachments: [], configuration: nil)
        XCTAssertEqual(sent.id, "in-server-99", "Returned message ID must match server inputId so ThreadDetailViewModel reconciles without duplicate bubble")

        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-1", machineID: "env-demo-mac")
        XCTAssertTrue(detail.outboxEntries.isEmpty, "Delivered send_input must ack outbox so no stuck Queued row remains")

        let threadCounter = LockedCounter()
        let threadObserver = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: nil) { notif in
            if (notif.userInfo?["rawThreadId"] as? String) == "thr-1" {
                threadCounter.increment()
            }
        }
        defer { NotificationCenter.default.removeObserver(threadObserver) }
        let liveEvent = #"{"type":"thread_event","subId":"st1","threadId":"thr-1","line":{"v":1,"seq":3,"at":"2026-12-19T02:48:03Z","type":"item.completed","item":{"id":"it-2","type":"assistant_message","text":"Live follow-up.","streaming":false}}}"#
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: liveEvent)
        XCTAssertEqual(threadCounter.value, 1, "Live thread_event must post .goatLiveThreadDidChange for open thread refresh")
    }

    func testP5DeduplicatedThreadApprovalAndCodexRequestIDResolution() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-demo-mac","label":"Demo Mac"}"#
            )
        }
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                let page = """
                {"lines":[
                  {"v":1,"seq":1,"at":"2026-12-19T02:48:01Z","type":"request.opened","requestId":"codex:1:900","kind":"approval","title":"Run command","context":"git status"},
                  {"v":1,"seq":2,"at":"2026-12-19T02:48:02Z","type":"item.completed","item":{"id":"it-appr","type":"approval_request","requestId":"codex:1:900","prompt":"Run git status"}}
                ]}
                """
                return (true, page, nil)
            }
            return (true, "{}", nil)
        }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // 1. Thread feed must deduplicate request.opened + item.completed(approval_request) with same requestId.
        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-900", machineID: "env-demo-mac")
        let approvalCards = detail.messages.compactMap(\.inlineApproval)
        XCTAssertEqual(approvalCards.count, 1, "Approval card must not appear twice for the same requestId")
        XCTAssertEqual(approvalCards.first?.decisionID, "codex:1:900")

        // 2. Resolving by raw Codex requestId MUST succeed even when inbox item.id differs!
        let inboxJSON = """
        {"type":"inbox","subId":"si1","items":[{"id":"pending:thr-900:codex:1:900","source":"pending_request","kind":"approval","title":"Run command","context":"git status","status":"open","pending":{"threadId":"thr-900","requestId":"codex:1:900","approval":{"kind":"command","prompt":"git status"}}}]}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: inboxJSON)

        try await client.resolveDecision(decisionID: "codex:1:900", action: .approve)
        let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["threadId"] as? String, "thr-900")
        XCTAssertEqual(params["requestId"] as? String, "codex:1:900")
        XCTAssertEqual(params["outcome"] as? String, "accept")
    }

    func testL8WorkLogFeedProjectionIncludesTypedActivitiesAndRealDates() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-demo-mac","label":"Demo Mac"}"#
            )
        }
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                let page = """
                {"lines":[
                  {"v":1,"seq":1,"at":"2026-12-19T02:48:00Z","type":"input.accepted","inputId":"in-1","text":"Fix flaky retry"},
                  {"v":1,"seq":2,"at":"2026-12-19T02:48:01Z","type":"run.started","runId":"run-42"},
                  {"v":1,"seq":3,"at":"2026-12-19T02:48:01Z","type":"item.completed","runId":"run-42","item":{"id":"it-u","type":"user_message","text":"Fix flaky retry"}},
                  {"v":1,"seq":4,"at":"2026-12-19T02:48:02Z","type":"item.completed","runId":"run-42","item":{"id":"it-r","type":"reasoning","summary":"Inspect retry deadline race"}},
                  {"v":1,"seq":5,"at":"2026-12-19T02:48:04Z","type":"item.completed","runId":"run-42","item":{"id":"it-cmd","type":"command_execution","command":"cargo test -p goat2-mesh","output":"50 runs, 0 failures","exitCode":0}},
                  {"v":1,"seq":6,"at":"2026-12-19T02:48:06Z","type":"item.completed","runId":"run-42","item":{"id":"it-ans","type":"assistant_message","text":"Fixed the deadline race."}},
                  {"v":1,"seq":7,"at":"2026-12-19T02:48:07Z","type":"run.finished","runId":"run-42"}
                ]}
                """
                return (true, page, nil)
            }
            return (true, "{}", nil)
        }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()

        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-work", machineID: "env-demo-mac")
        let feed = try XCTUnwrap(detail.feed, "L8-05: ThreadDetailSnapshot.feed must be populated from HostFrame::Page lines")
        XCTAssertEqual(feed.latestRun?.runID, "run-42")
        let activityKinds = feed.entries.compactMap { entry in
            if case .activity(let act) = entry { return act.kind }
            return nil
        }
        XCTAssertTrue(activityKinds.contains(.reasoning), "Expected reasoning activity in feed work log")
        XCTAssertTrue(activityKinds.contains(.commandExecution), "Expected commandExecution activity in feed work log")
        let firstMsg = feed.entries.compactMap { entry -> ThreadFeedMessage? in
            if case .message(let msg) = entry { return msg }
            return nil
        }.first
        XCTAssertNotNil(firstMsg?.createdAt, "L8-01: Feed messages must carry real parsed Date timestamps")
    }
}

private final class LockedCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() { lock.withLock { count += 1 } }
    var value: Int { lock.withLock { count } }
}
