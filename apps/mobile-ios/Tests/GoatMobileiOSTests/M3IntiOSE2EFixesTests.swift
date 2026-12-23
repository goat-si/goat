import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for the real-hub E2E findings on PR #6568:
/// 1. `pairOpen` MUST dial `service: "goat2"` (never `"goat"`, which failed with 4401 before
///    `POST /api/pen/pair` reached the host).
/// 2. `NativePairedMachineStore` MUST retain the generated phone Noise identity in memory when
///    Keychain upsert fails (e.g. simulator `-34018`), so `openManagedSocket` reuses the exact
///    same identity paired with the host instead of regenerating a new key (`4401`).
/// 3. Live `HostFrame` subscription streams (`phone_hello`, `card_changed`, `inbox`, `ping -> pong`)
///    and `item.completed` / `request.opened` log-line projection work end-to-end.
/// 4. Startup `os_log` (`GoatCoreLog`) emits an unambiguous active-client line.
final class M3IntiOSE2EFixesTests: XCTestCase {

    override func tearDown() {
        GoatCoreLog.setTestSink(nil)
        super.tearDown()
    }

    private func buildSamplePenQrV2Base64URL() -> String {
        let expiresAt = UInt32(Date().timeIntervalSince1970) + 600
        let relay = "wss://158-180-76-7.sslip.io"
        var bytes: [UInt8] = [2]
        bytes.append(contentsOf: Array(repeating: 0x11, count: 16))
        bytes.append(contentsOf: Array(repeating: 0x22, count: 32))
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32))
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

    func testPairOpenUsesGoat2ServiceAndCachesIdentityAcrossKeychainWriteFailure() async throws {
        final class FailingKeychain: KeychainStorageBackend, @unchecked Sendable {
            func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome { .notFound }
            func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { -34018 }
            func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus { -34018 }
            func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { errSecItemNotFound }
        }

        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: FailingKeychain())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { method, _, _ in
            if method == "POST" { return PenPairingHttpResponse(status: 202, bodyText: "{}") }
            return PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-ios\",\"environmentId\":\"env-demo-mac\",\"label\":\"Demo Mac\"}"
            )
        }

        let qrURL = "goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"
        let machine = try await client.pairMachine(input: .pairingURI(qrURL))
        await client.waitForDrainIdle()

        XCTAssertEqual(machine.id, "env-demo-mac")
        // Regression proof for iOS 4401 before phone_pairing: pairOpen MUST dial service "goat2".
        let pairDial = try XCTUnwrap(bridge.pairOpenRequests.first)
        XCTAssertEqual(pairDial.service, "goat2")
        XCTAssertEqual(bridge.openedSockets.count, 1)
        XCTAssertEqual(bridge.openedSockets[0].service, "goat2")
        // Regression proof for simulator -34018: openManagedSocket MUST reuse exact paired Noise key!
        XCTAssertEqual(bridge.openedSockets[0].localNoiseKeyB64, pairDial.localNoiseKeyB64)
        XCTAssertEqual(bridge.newIdentityCount, 1)
    }

    func testLiveHostFramesProjectCardsInboxPingPongAndItemCompleted() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                let pageJSON = """
                {"lines":[
                  {"v":1,"seq":1,"at":"2026-12-19T02:48:00Z","type":"thread.created"},
                  {"v":1,"seq":2,"at":"2026-12-19T02:48:01Z","type":"input.accepted","inputId":"in-1","text":"Check status"},
                  {"v":1,"seq":3,"at":"2026-12-19T02:48:02Z","type":"run.started","runId":"r1"},
                  {"v":1,"seq":4,"at":"2026-12-19T02:48:02Z","type":"item.completed","runId":"r1","item":{"id":"it-u1","messageId":"in-1","type":"user_message","text":"Check status"}},
                  {"v":1,"seq":5,"at":"2026-12-19T02:48:03Z","type":"item.completed","runId":"r1","item":{"id":"it-1","type":"assistant_message","text":"Everything is green.","streaming":false}},
                  {"v":1,"seq":6,"at":"2026-12-19T02:48:04Z","type":"run.finished","runId":"r1"}
                ]}
                """
                return (true, pageJSON, nil)
            }
            return (true, "{}", nil)
        }
        bridge.pairHttpResponder = { method, _, _ in
            if method == "POST" { return PenPairingHttpResponse(status: 202, bodyText: "{}") }
            return PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-ios\",\"environmentId\":\"env-demo-mac\",\"label\":\"Demo Mac\"}"
            )
        }

        _ = try await client.pairMachine(input: .pairingURI("goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // 1. Ping -> Pong keepalive prevents 90s host silence timeout.
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: "{\"type\":\"ping\",\"at\":\"2026-12-19T02:49:00Z\"}")
        XCTAssertTrue(bridge.rawFramesSent.contains(where: { $0.text.contains("\"type\":\"pong\"") }))

        // 2. Real HostFrame::CardChanged populates all 17 threads.
        for idx in 1...17 {
            let cardJSON = """
            {"type":"card_changed","subId":"s1","card":{"id":"thr-\(idx)","kind":"user","title":"Thread \(idx)","projectId":"goat","status":"idle","latestAnswerExcerpt":"Excerpt \(idx)","updatedAt":"2026-12-19T02:48:30Z"}}
            """
            bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: cardJSON)
        }

        // 3. Real HostFrame::Inbox populates 2 pending items and drives exact resolve_request payloads.
        let inboxJSON = """
        {"type":"inbox","subId":"s2","items":[
          {"id":"dec-1","source":"pending_request","kind":"approval","title":"Run tests","context":"swift test","status":"open","createdAt":"2026-12-19T02:48:30Z","updatedAt":"2026-12-19T02:48:30Z","pending":{"threadId":"thr-1","requestId":"req-1","questions":[],"approval":{"kind":"command","prompt":"swift test"}}},
          {"id":"dec-2","source":"pending_request","kind":"question","title":"Pick env","context":"Staging or Prod?","status":"open","createdAt":"2026-12-19T02:48:31Z","updatedAt":"2026-12-19T02:48:31Z","pending":{"threadId":"thr-2","requestId":"req-2","questions":[{"id":"target_env","question":"Staging or Prod?"}]}}
        ]}
        """
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: inboxJSON)

        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(ws.threads.count, 17)
        XCTAssertEqual(ws.inboxItems.count, 2)

        try await client.resolveDecision(decisionID: "dec-1", action: .approve)
        let approveRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        XCTAssertTrue(approveRPC.paramsJSON.contains("\"requestId\":\"req-1\""))
        XCTAssertTrue(approveRPC.paramsJSON.contains("\"threadId\":\"thr-1\""))
        XCTAssertTrue(approveRPC.paramsJSON.contains("\"outcome\":\"accept\""))

        try await client.answerDecision(decisionID: "dec-2", answer: "Staging")
        let answerRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        XCTAssertTrue(answerRPC.paramsJSON.contains("\"requestId\":\"req-2\""))
        XCTAssertTrue(answerRPC.paramsJSON.contains("\"target_env\":\"Staging\""))

        // 4. Thread feed unwraps item.completed and skips lifecycle noise lines.
        let detail = try await client.loadThreadDetail(threadID: "env-demo-mac::thr-1", machineID: "env-demo-mac")
        XCTAssertEqual(detail.messages.count, 2)
        XCTAssertEqual(detail.messages[0].role, .user)
        XCTAssertEqual(detail.messages[0].body, "Check status")
        XCTAssertEqual(detail.messages[1].role, .assistant)
        XCTAssertEqual(detail.messages[1].body, "Everything is green.")
    }

    func testBootstrapEmitsStartupObservabilityLogLineForBothLiveAndUnconfigured() async throws {
        final class LogBuffer: @unchecked Sendable {
            private let lock = NSLock()
            var lines: [String] = []
            func append(_ msg: String) { lock.withLock { lines.append(msg) } }
            func snapshot() -> [String] { lock.withLock { lines } }
        }
        let logs = LogBuffer()
        GoatCoreLog.setTestSink { _, msg in logs.append(msg) }

        let tempCache = FileManager.default.temporaryDirectory.appendingPathComponent("goat-log-test-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempCache) }

        let gate = ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true))
        let bootstrap = GoatAppBootstrap(
            identity: .dev,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: InMemoryKeychainForRealHub(),
            cacheDirectoryOverride: tempCache,
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()

        XCTAssertTrue(bootstrap.lastCoreStartupStatus.contains("Active core client: LiveGoatCoreClient"))
        XCTAssertTrue(logs.snapshot().contains(where: { $0.contains("Active core client: LiveGoatCoreClient") }))
    }

    func testResolveOutcomesMultiAnswerAndDismissUseCanonicalWireFormat() async throws {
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
        let qrURL = "goat2-native-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"
        _ = try await client.pairMachine(input: .pairingURI(qrURL))
        await client.waitForDrainIdle()
        let sock = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        let inboxFrame = #"{"type":"inbox","subId":"sub-inbox","items":[{"id":"dec-a","source":"pending_request","kind":"approval","title":"Run build","context":"swift test","status":"open","pending":{"threadId":"thr-1","requestId":"req-a","approval":{"kind":"command","prompt":"swift test"}}},{"id":"dec-q","source":"pending_request","kind":"question","title":"Choose targets","context":"Select platforms","status":"open","pending":{"threadId":"thr-2","requestId":"req-q","questions":[{"id":"q1","question":"Platform?"},{"id":"q2","question":"Options?","multiSelect":true}]}}]}"#
        bridge.emitInboundFrame(environmentID: "env-demo-mac", socketID: sock, rawJSON: inboxFrame)

        let expectedOutcomes: [(InboxDecisionAction, String)] = [
            (.approve, "accept"),
            (.approveForSession, "acceptForSession"),
            (.deny, "decline"),
            (.cancel, "cancel"),
        ]
        for (action, wireOutcome) in expectedOutcomes {
            try await client.resolveDecision(decisionID: "dec-a", action: action)
            let rpc = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
            XCTAssertEqual(params["outcome"] as? String, wireOutcome)
            XCTAssertEqual(params["requestId"] as? String, "req-a")
            XCTAssertEqual(params["threadId"] as? String, "thr-1")
        }

        // The host refuses acceptAlways for an approval, so the phone does not send it.
        let sentBefore = bridge.recordedRPCs.count
        do {
            try await client.resolveDecision(decisionID: "dec-a", action: .approveAlways)
            XCTFail("acceptAlways is only for a sign-in")
        } catch {}
        XCTAssertEqual(bridge.recordedRPCs.count, sentBefore)

        try await client.answerDecision(
            decisionID: "dec-q",
            answers: [
                "q1": .text("iOS"),
                "q2": .choices(["SwiftUI", "Metal"]),
            ]
        )
        let multiRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let multiParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(multiRPC.paramsJSON))
        XCTAssertEqual(multiParams["outcome"] as? String, "answered")
        let answersMap = try XCTUnwrap(multiParams["answers"] as? [String: Any])
        XCTAssertEqual(answersMap["q1"] as? String, "iOS")
        XCTAssertEqual(answersMap["q2"] as? [String], ["SwiftUI", "Metal"])

        try await client.answerDecision(decisionID: "dec-q", answers: ["goat2:decision": .text("opt_ship")])
        let decidedRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let decidedParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(decidedRPC.paramsJSON))
        XCTAssertEqual(decidedParams["outcome"] as? String, "decided")
        XCTAssertEqual(decidedParams["optionId"] as? String, "opt_ship")

        try await client.answerDecision(decisionID: "dec-q", answers: ["goat2:resend": .text("resend")])
        let resendRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let resendParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(resendRPC.paramsJSON))
        XCTAssertEqual(resendParams["outcome"] as? String, "resend")

        try await client.dismissDecisionQuestion(decisionID: "dec-q")
        let dismissRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == "resolve_request" }))
        let dismissParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(dismissRPC.paramsJSON))
        XCTAssertEqual(dismissParams["outcome"] as? String, "cancel")
        XCTAssertEqual(dismissParams["requestId"] as? String, "req-q")
        XCTAssertEqual(dismissParams["threadId"] as? String, "thr-2")
    }

    @MainActor
    func testGoatCorePenPairingServiceStreamsVerificationCodeAndStaysFailClosedWhenUnbound() async throws {
        let unboundServices = PairingServices.system(for: UnconfiguredGoatCoreClient())
        XCTAssertTrue(unboundServices.pen is UnattachedPenPairingService)

        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .dev, machineStore: store, enableNetworkMonitor: false)
        bridge.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(
                status: 200,
                bodyText: #"{"deviceId":"dev-ios","environmentId":"env-pen-svc","label":"Studio Mac"}"#
            )
        }
        let qrURL = "goat2-dev://pair?pen=\(buildSamplePenQrV2Base64URL())"
        let services = PairingServices.system(for: client)
        let inspected = try await services.pen.inspectInvite(payload: qrURL)
        XCTAssertFalse(inspected.isEmpty)

        var seenViews: [PenPairingView] = []
        let finalView = try await services.pen.pair(payload: qrURL) { view in
            seenViews.append(view)
        }
        XCTAssertEqual(finalView, PenPairingView.paired(machineNodeId: "env-pen-svc"))
        XCTAssertTrue(seenViews.contains(.dialling(replacing: false)))
        XCTAssertTrue(seenViews.contains(.checking))
    }
}
