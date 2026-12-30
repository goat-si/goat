import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import UserNotifications
import XCTest
@testable import GoatMobileiOSCore

/// RED -> GREEN regression suite for Wave 2 Batch 1 P0 #1-#5 (R2-5).
@MainActor
final class Wave2Batch1P0RegressionTests: XCTestCase {
    private nonisolated(unsafe) var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("w2b1-p0-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDown() {
        if let tempDir { try? FileManager.default.removeItem(at: tempDir) }
        LiveActivityActionCenter.shared.install { _ in }
    }

    // MARK: - P0 #1: Preserve requestID & route needs_you push straight to thread/decision

    func testP0_1_NeedsYouPushRoutesToThreadWhenThreadPresentAndDecisionsWhenOnlyRequestID() {
        // Thread-bearing needs_you push must route straight to its thread (not unfiltered Inbox).
        let withThread = GoatDeepLink.fromNotificationUserInfo([
            "kind": "needs_you",
            "environmentId": "env-1",
            "threadId": "thr-42",
            "requestId": "req-99",
        ])
        XCTAssertEqual(
            withThread,
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-1", threadId: "env-1::thr-42"))))
        )

        // Threadless needs_you push with requestId must route to Decisions (not unfiltered Inbox).
        let withRequestOnly = GoatDeepLink.fromNotificationUserInfo([
            "kind": "needs_you",
            "environmentId": "env-1",
            "requestId": "req-99",
        ])
        XCTAssertEqual(withRequestOnly, .route(.decisions))

        // Bare needs_you without threadId or requestId still falls back to Inbox.
        let bare = GoatDeepLink.fromNotificationUserInfo(["kind": "needs_you"])
        XCTAssertEqual(bare, .tab(.inbox))
    }

    // MARK: - P0 #3: iOS explicit-dials non-home paired machine on thread open

    func testP0_3_ExplicitDialsNonHomePairedMachineOnThreadOpen() async throws {
        let bridge = FakeNativeClientBridge()
        let backend = InMemoryKeychainBackend()
        let store = NativePairedMachineStore(backend: backend, accessGroup: nil)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-home",
                nodeID: "node-home",
                displayName: "Home Mac",
                remoteNoisePubB64: Data(repeating: 0x11, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
            PersistedPairedMachineRecord(
                environmentID: "env-second",
                nodeID: "node-second",
                displayName: "Work Mac",
                remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        // Startup auto-dials only the home machine.
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), ["node-home"])

        // Opening a thread on the non-home paired machine must explicitly dial it.
        _ = try await client.readThread(threadID: "thr-second", machineID: "env-second", over: .nothing)
        XCTAssertTrue(
            bridge.openedSockets.contains(where: { $0.nodeID == "node-second" }),
            "Opening a thread on a non-home paired machine must trigger an explicit direct dial"
        )
    }

    // MARK: - P0 #4: Share Extension accepts iPhone HEIC & keeps 48MP HEIC as vision image

    func testP0_4_ShareContentAcceptsHEICPhotoAndTranscodesToVisionImage() async throws {
        let heicURL = tempDir.appendingPathComponent("IMG_0001.HEIC")
        let heicData = try makeSolidImageData(width: 64, height: 64, type: .heic)
        try heicData.write(to: heicURL)

        let reader = LocalIncomingShareFileReader(ownedDirectories: [tempDir], attachmentsDirectoryURL: tempDir)
        let draft = try await buildIncomingShareDraft(
            id: "share-heic-1",
            createdAtMs: 1,
            payloads: [
                IncomingSharePayload(
                    shareType: .image,
                    value: heicURL.absoluteString,
                    mimeType: "image/heic",
                    originalName: "IMG_0001.HEIC",
                    sizeBytes: heicData.count
                ),
            ],
            fileReader: reader
        )
        XCTAssertTrue(draft.warnings.isEmpty, "Unexpected warnings: \(draft.warnings)")
        XCTAssertEqual(draft.attachments.count, 1)
        XCTAssertEqual(draft.attachments.first?.type, "image")
        XCTAssertTrue(
            ["image/jpeg", "image/png"].contains(draft.attachments.first?.mimeType ?? ""),
            "HEIC share must be transcoded to JPEG/PNG vision image, got \(draft.attachments.first?.mimeType ?? "nil")"
        )
        XCTAssertNotNil(draft.attachments.first?.dataURL)
        XCTAssertFalse(FileManager.default.fileExists(atPath: heicURL.path), "Temp HEIC file should be released")
    }

    func testP0_4_ShareSourceFileDetectsCompatibleHEICBrandAnd48MPDownscalesOffMainActor() async throws {
        // ISO BMFF ftyp box with major brand "mp41" and compatible brand "heic" at bytes 16..<20.
        var header = Data([0x00, 0x00, 0x00, 0x18])
        header.append(contentsOf: "ftypmp41".utf8)
        header.append(contentsOf: [0x00, 0x00, 0x00, 0x00])
        header.append(contentsOf: "heic".utf8)
        header.append(contentsOf: "mif1".utf8)
        XCTAssertEqual(
            ShareSourceFile.imageFormat(of: header),
            ShareSourceFile.ImageFormat(fileExtension: "heic", mimeType: "image/heic")
        )

        // High-detail HEIC forced through a tight output byte cap must downscale & stay a vision JPEG image.
        let heicURL = tempDir.appendingPathComponent("48mp-sim.heic")
        let noisyHEIC = try makeNoisyImageData(width: 2400, height: 1800, type: .heic)
        try noisyHEIC.write(to: heicURL)
        let tightCap: UInt64 = 120_000
        let transcoded = await LiveGoatCoreClient.transcodeHEICForUploadOffMainActor(
            from: heicURL,
            originalName: "IMG_48MP.HEIC",
            maxOutputBytes: tightCap
        )
        let result = try XCTUnwrap(transcoded, "Oversized HEIC must downscale to stay a vision image instead of returning nil")
        defer { try? FileManager.default.removeItem(at: result.url) }
        XCTAssertEqual(result.mimeType, "image/jpeg")
        XCTAssertEqual(result.fileName, "IMG_48MP.jpg")
        XCTAssertLessThanOrEqual(result.sizeBytes, tightCap)
        let classified = try LiveGoatCoreClient.classifyAttachmentUpload(
            attachment: ComposerAttachmentItem(
                id: "a1", fileName: result.fileName, mimeType: result.mimeType, sizeLabel: "100 KB", localURI: result.url.absoluteString
            ),
            sizeBytes: result.sizeBytes
        )
        XCTAssertEqual(classified.wireType, "image")
    }

    // MARK: - P0 #2a: Cold lock-screen Approve dials before consuming single-use receipt

    func testP0_2a_ColdApproveDialsBeforeConsumingSingleUseReceiptAndPreservesReceiptOnDialFailure() async throws {
        let bridge = FakeNativeClientBridge()
        let backend = InMemoryKeychainBackend()
        let store = NativePairedMachineStore(backend: backend, accessGroup: nil)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-cold",
                nodeID: "node-cold",
                displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        let ledger = ApprovalAlertReceiptLedger(inMemory: true)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let receipt = ApprovalAlertReceipt(
            receiptID: "rcpt-cold-1",
            source: .sealedPush,
            notificationIdentifier: "notif-cold-1",
            eventID: "ev-cold-1",
            environmentID: "env-cold",
            threadID: "thr-cold-1",
            requestID: "req-cold-1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval needed",
            shownBody: "make test",
            issuedAtMs: nowMs,
            expiresAtMs: nowMs + 60_000
        )
        XCTAssertTrue(ledger.record(receipt))

        let payload = InteractiveNotificationPayload(
            environmentID: "env-cold", threadID: "thr-cold-1", requestID: "req-cold-1", alertKind: "needs_you"
        )
        let delivery = NotificationDeliveryContext(
            isRemotePush: true,
            notificationIdentifier: "notif-cold-1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command",
            shownSubtitle: "Approval needed",
            shownBody: "make test",
            receiptID: "rcpt-cold-1",
            eventID: "ev-cold-1"
        )

        // 1. Forged delivery (wrong title) must reject BEFORE dialing any socket.
        let forgedDelivery = NotificationDeliveryContext(
            isRemotePush: true,
            notificationIdentifier: "notif-cold-1",
            categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Forged",
            shownSubtitle: "Approval needed",
            shownBody: "make test",
            receiptID: "rcpt-cold-1",
            eventID: "ev-cold-1"
        )
        let forgedOutcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: client,
            delivery: forgedDelivery,
            ledger: ledger,
            timeoutSeconds: 0.2
        )
        if case .rejected = forgedOutcome {} else { XCTFail("Expected .rejected for forged alert, got \(forgedOutcome)") }
        XCTAssertTrue(bridge.openedSockets.isEmpty, "Forged approval must fail closed before dialing")

        // 2. Real delivery while host stays unreachable: dials explicitly, fails cleanly, does NOT burn single-use receipt!
        let offlineOutcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: client,
            delivery: delivery,
            ledger: ledger,
            timeoutSeconds: 1.0
        )
        switch offlineOutcome {
        case .failed, .timedOut: break
        default: XCTFail("Expected .failed or .timedOut while host offline, got \(offlineOutcome)")
        }
        XCTAssertEqual(bridge.openedSockets.first?.nodeID, "node-cold", "Cold lock-screen approve must explicitly dial host")

        // Receipt must STILL be unconsumed after failed dial!
        let stillValid = NotificationActionSecurityGuard.validateDeliveryReceipt(
            delivery: delivery, payload: payload, ledger: ledger
        )
        XCTAssertEqual(stillValid, .verified(receipt), "Failed cold dial must not consume the single-use receipt")

        // 3. Once the host connects and delivers the matching fresh inbox item, Approve succeeds AND consumes the receipt!
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-cold", socketID: socket, state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()
        bridge.rpcStructuredResponder = { _, _ in (true, "{}", nil, nil) }
        bridge.emitInboundFrame(environmentID: "env-cold", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "environmentId": "env-cold", "nodeId": "node-cold", "label": "Studio",
            "trustLevel": "owner", "platform": "darwin", "scopes": ["orchestration:read", "orchestration:operate"],
        ]))
        bridge.emitInboundFrame(environmentID: "env-cold", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "inbox",
            "items": [[
                "id": "pending:thr-cold-1:req-cold-1",
                "source": "pending_request",
                "kind": "approval",
                "status": "open",
                "title": "Run a command",
                "from": ["threadId": "thr-cold-1"],
                "createdAt": "2026-12-29T08:00:00Z",
                "pending": [
                    "threadId": "thr-cold-1",
                    "requestId": "req-cold-1",
                    "kind": "approval",
                    "approval": ["kind": "command", "prompt": "make test"],
                ],
            ]],
        ]))
        await client.waitForDrainIdle()

        let acceptedOutcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: client,
            delivery: delivery,
            ledger: ledger,
            timeoutSeconds: 2.0
        )
        XCTAssertEqual(acceptedOutcome, .accepted)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count, 1)

        // Single-use receipt must now be consumed: replay is rejected!
        let replayOutcome = await InteractiveNotificationActionCoordinator.handleAction(
            actionIdentifier: InteractiveNotificationActionCoordinator.approveActionIdentifier,
            userText: nil,
            payload: payload,
            client: client,
            delivery: delivery,
            ledger: ledger,
            timeoutSeconds: 2.0
        )
        if case .rejected = replayOutcome {} else { XCTFail("Expected .rejected on receipt replay, got \(replayOutcome)") }
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "resolve_request" }.count, 1)
    }

    // MARK: - An action on a connection that was open before the app left the screen

    /// What the computer still says on the old connection when it is asked for its status.
    private enum OldConnection: CaseIterable { case answers, silent, onlyUntagged, busyWithoutAnswer }

    private final class KeptPhone: @unchecked Sendable {
        let bridge = FakeNativeClientBridge(), client: LiveGoatCoreClient
        private(set) var socket = ""
        private let lock = NSLock(), old: OldConnection
        private var greeted: Set<String> = [], isTalking = true

        init(_ old: OldConnection) async throws {
            self.old = old
            let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: nil)
            store.savePairedMachines([PersistedPairedMachineRecord(
                environmentID: "env-kept", nodeID: "node-kept", displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )])
            client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
            bridge.rpcStructuredResponder = { _, _ in (true, "{}", nil, nil) }
            bridge.onRawText = { [weak self] in self?.reply(on: $0, to: $1) }
            _ = try await client.loadWorkspaceSnapshot()
            await client.waitForDrainIdle()
            socket = bridge.openedSockets.first?.socketID ?? ""
        }

        func stopTalking() { lock.withLock { isTalking = false } }
        func probes(on socket: String) -> [String] {
            bridge.rawFramesSent.filter { $0.socketID == socket && $0.text.contains("subscribe_host_status") }.map(\.text)
        }
        func sent(_ method: String) -> [FakeNativeClientBridge.RecordedRPC] { bridge.recordedRPCs.filter { $0.method == method } }

        private func emit(_ socket: String, _ frame: [String: Any]) {
            bridge.emitInboundFrame(environmentID: "env-kept", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame))
        }

        private func reply(on socket: String, to text: String) {
            if lock.withLock({ greeted.insert(socket).inserted }) {
                emit(socket, ["type": "phone_hello", "environmentId": "env-kept", "nodeId": "node-kept", "label": "Studio", "trustLevel": "owner",
                              "platform": "darwin", "scopes": ["orchestration:read", "orchestration:operate"]])
            }
            guard let frame = LiveGoatCoreClientProjections.parseJSONObject(text), let id = frame["subId"] as? String else { return }
            switch (frame["type"] as? String, socket == self.socket ? old : .answers) {
            case ("subscribe_inbox", _):
                emit(socket, ["type": "inbox", "subId": id, "items": [[
                    "id": "pending:thr-1:req-1", "source": "pending_request", "kind": "approval", "status": "open", "title": "Run a command",
                    "from": ["threadId": "thr-1"], "createdAt": "2026-12-29T08:00:00Z",
                    "pending": ["threadId": "thr-1", "requestId": "req-1", "kind": "approval", "approval": ["kind": "command", "prompt": "make test"]],
                ]]])
            case ("subscribe_host_status", .answers): emit(socket, ["type": "host_status", "subId": id])
            case ("subscribe_host_status", .onlyUntagged): emit(socket, ["type": "host_status"])
            case ("subscribe_host_status", .busyWithoutAnswer): talk(on: socket)
            default: return
            }
        }

        private func talk(on socket: String) {
            Task { [weak self] in
                while let self, self.lock.withLock({ self.isTalking }) {
                    self.emit(socket, ["type": "host_status"])
                    try? await Task.sleep(for: .milliseconds(5))  // discipline-allow: test-fixed-sleep the pace of a busy link
                }
            }
        }
    }

    private struct Alert {
        let ledger = ApprovalAlertReceiptLedger(inMemory: true)
        let payload = InteractiveNotificationPayload(environmentID: "env-kept", threadID: "thr-1", requestID: "req-1", alertKind: "needs_you")
        let delivery = NotificationDeliveryContext(
            isRemotePush: true, notificationIdentifier: "n-1", categoryIdentifier: InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier,
            shownTitle: "Run a command", shownSubtitle: "Approval needed", shownBody: "make test", receiptID: "r-1", eventID: "e-1"
        )

        init() {
            let now = Int64(Date().timeIntervalSince1970 * 1000)
            XCTAssertTrue(ledger.record(ApprovalAlertReceipt(
                receiptID: "r-1", source: .sealedPush, notificationIdentifier: "n-1", eventID: "e-1", environmentID: "env-kept", threadID: "thr-1",
                requestID: "req-1", categoryIdentifier: delivery.categoryIdentifier, shownTitle: "Run a command", shownSubtitle: "Approval needed",
                shownBody: "make test", issuedAtMs: now, expiresAtMs: now + 60_000
            )))
        }

        var isUnused: Bool {
            if case .verified = NotificationActionSecurityGuard.validateDeliveryReceipt(delivery: delivery, payload: payload, ledger: ledger) { return true }
            return false
        }

        func tap(_ action: String, on phone: KeptPhone, timeout: TimeInterval = 3) async -> InteractiveNotificationActionOutcome {
            await InteractiveNotificationActionCoordinator.handleAction(
                actionIdentifier: action, userText: nil, payload: payload, client: phone.client, delivery: delivery, ledger: ledger, timeoutSeconds: timeout
            )
        }
    }

    func testAnApprovalFromTheLockScreenProvesTheOldConnectionFirst() async throws {
        for old in OldConnection.allCases {
            let phone = try await KeptPhone(old), alert = Alert()
            phone.client.handleSceneDidEnterBackground()
            let outcome = await alert.tap(InteractiveNotificationActionCoordinator.approveActionIdentifier, on: phone, timeout: old == .answers ? 10 : 3)
            phone.stopTalking()
            let opened = phone.bridge.openedSockets.map(\.socketID), sent = phone.sent("resolve_request")
            XCTAssertEqual(phone.probes(on: phone.socket).count, 1, "\(old)")
            switch old {
            case .answers:
                XCTAssertEqual(outcome, .accepted)
                XCTAssertEqual(opened, [phone.socket])
                XCTAssertEqual(sent.map(\.socketID), [phone.socket])
            case .silent, .onlyUntagged:
                XCTAssertEqual(outcome, .accepted, "\(old)")
                XCTAssertEqual(opened.count, 2, "\(old): one replacement")
                XCTAssertEqual(phone.bridge.closedSockets, [phone.socket])
                XCTAssertEqual(sent.map(\.socketID), [opened.last], "\(old): sent once, on the new connection")
            case .busyWithoutAnswer:
                guard case .failed = outcome else { XCTFail("\(outcome)"); continue }
                XCTAssertEqual(opened, [phone.socket], "It still delivers, maybe the answer to another action")
                XCTAssertEqual(phone.bridge.closedSockets, [])
                XCTAssertEqual(sent.count, 0)
            }
            XCTAssertEqual(alert.isUnused, old == .busyWithoutAnswer, "\(old)")
        }
    }

    func testActionsThatWakeTogetherDialOnce() async throws {
        for _ in 0..<20 {
            let phone = try await KeptPhone(.silent), client = phone.client
            client.handleSceneDidEnterBackground()
            XCTAssertTrue(client.teardownLiveSocketForReconnect(environmentID: "env-kept", socketID: phone.socket, reason: "test"))
            DispatchQueue.concurrentPerform(iterations: 8) { _ in client.explicitDialPairedMachineIfNeeded(environmentID: "env-kept") }
            XCTAssertEqual(phone.bridge.openedSockets.count, 2)
        }
    }

    /// iOS started the app for an action and suspended it. No window ever said that the app left.
    func testAnAppThatWasNeverOnScreenDoesNotTrustItsConnectionEither() async throws {
        defer { ForegroundPresenceStore.shared.reset() }
        ForegroundPresenceStore.shared.noteLaunch(inBackground: true)
        let phone = try await KeptPhone(.silent)
        let outcome = await Alert().tap(InteractiveNotificationActionCoordinator.denyActionIdentifier, on: phone)
        XCTAssertEqual(outcome, .accepted)
        XCTAssertEqual(phone.sent("resolve_request").map(\.socketID), [phone.bridge.openedSockets.last?.socketID])
        XCTAssertEqual(phone.bridge.closedSockets, [phone.socket])
        ForegroundPresenceStore.shared.setAppLifecycle(active: true, visible: true)
        XCTAssertFalse(ForegroundPresenceStore.shared.wasLaunchedInBackground)
    }

    func testAnActionThatRanOutOfTimeWhileAskingSendsNothing() async throws {
        for (action, text) in [(InteractiveNotificationActionCoordinator.replyActionIdentifier, "Yes"), (InteractiveNotificationActionCoordinator.denyActionIdentifier, nil)] {
            let phone = try await KeptPhone(.silent), alert = Alert(), client = phone.client
            client.handleSceneDidEnterBackground()
            let tap = Task {
                await InteractiveNotificationActionCoordinator.handleAction(
                    actionIdentifier: action, userText: text, payload: alert.payload, client: client, delivery: alert.delivery, ledger: alert.ledger
                )
            }
            await eventually("The old connection is asked") { !phone.probes(on: phone.socket).isEmpty }
            tap.cancel()
            _ = await tap.value
            await client.waitForDrainIdle()
            XCTAssertEqual(phone.bridge.recordedRPCs.filter { ["resolve_request", "send_message"].contains($0.method) }.count, 0, action)
            XCTAssertEqual(phone.bridge.outboxEntries.count, 0, action)
            XCTAssertEqual(phone.bridge.closedSockets, [], "Nothing says that the connection is dead")
            XCTAssertTrue(alert.isUnused)
        }
    }

    // MARK: - P0 #5: DiagnosticsStore zero-redaction when closed & O(1) streaming tail UTF-16 tracking

    func testP0_5_LiveStreamDiagnosticsSkipsRedactionWhileClosedAndRedactsLazilyWithCache() {
        let store = LiveStreamDiagnosticsStore(clock: { Date(timeIntervalSince1970: 1_800_000_000) })
        let secret = "sk-" + String(repeating: "Ab12", count: 8)
        for i in UInt64(0)..<200 {
            store.recordThreadStreamEvent(
                environmentID: "env-\(secret)",
                threadID: "thr-1",
                deltaItemID: "item-1",
                deltaOffsetUTF16: i * 5,
                deltaCharCount: 5,
                deltaIsFinal: false,
                deltaRevision: i
            )
        }
        // Closed diagnostics: ZERO redaction calls during all 200 streaming deltas!
        XCTAssertEqual(store.redactionCount, 0, "Closed diagnostics must perform zero redactions per streaming delta")
        XCTAssertEqual(store.timesWritten, 0)

        // Opening diagnostics redacts lazily and scrubs embedded secrets.
        let report = store.currentReport()
        XCTAssertFalse(report.contains(secret), "Secrets must still be redacted when Diagnostics is read")
        XCTAssertTrue(report.contains("[REDACTED]"))
        let countAfterFirstRead = store.redactionCount
        XCTAssertEqual(countAfterFirstRead, 3, "Only the 3 distinct IDs (env, thread, item) should be redacted once")

        // Subsequent deltas on the same thread reuse cached redacted IDs without re-redacting.
        for i in UInt64(200)..<250 {
            store.recordThreadStreamEvent(
                environmentID: "env-\(secret)",
                threadID: "thr-1",
                deltaItemID: "item-1",
                deltaOffsetUTF16: i * 5,
                deltaCharCount: 5,
                deltaIsFinal: false,
                deltaRevision: i
            )
        }
        _ = store.currentReport()
        XCTAssertEqual(store.redactionCount, countAfterFirstRead, "Cached IDs must not trigger repeated redaction work")
    }

    func testP0_5_StreamingTailTracksUTF16OffsetInO1WithoutFullStringRescans() async throws {
        let vm = ThreadDetailViewModel(threadID: "env-1::thr-stream", machineID: "env-1", client: PreviewGoatCoreClient())
        await vm.load()
        var offset: UInt64 = 0
        let chunk = "Hello 👋 한글 " // Mix of ASCII, surrogate-pair emoji (2 UTF-16), and 3-byte UTF-8 Korean!
        let chunkUTF16 = UInt64(chunk.utf16.count)
        for _ in 0..<500 {
            vm.applyStreamingDelta(chunk, offsetUTF16: offset, itemID: "item-fast")
            offset += chunkUTF16
        }
        XCTAssertEqual(UInt64(vm.streamingTailText.utf16.count), offset)
        XCTAssertEqual(vm.perfStreamingUTF16FullScanCount, 0, "Steady-state streaming must perform zero full-string utf16.count rescans")

        // Overlapping splice resync keeps exact UTF-16 offset without drifting.
        let spliceOffset = offset - chunkUTF16
        vm.applyStreamingDelta("DONE✅", offsetUTF16: spliceOffset, itemID: "item-fast")
        let nextOffset = spliceOffset + UInt64("DONE✅".utf16.count)
        vm.applyStreamingDelta("!", offsetUTF16: nextOffset, itemID: "item-fast")
        XCTAssertTrue(vm.streamingTailText.hasSuffix("DONE✅!"))
        XCTAssertEqual(vm.perfStreamingUTF16FullScanCount, 0)
        vm.finalizeStreamingTail()
    }

    // MARK: - C-Gate R1 P1 & P2 Regression Tests

    func testP0_2b_ThreadAIProviderFailsClosedInsteadOfFallingBackToProjectDefault() async throws {
        let machine = MachineSummary(
            id: "env-1", name: "Studio", transportLabel: "Direct", status: .online, activeThreadCount: 2
        )
        let unknownSummary = ThreadSummary(
            id: "thr-unknown",
            title: "Cold Wake Thread",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            projectID: "proj-default-codex",
            providerID: nil
        )
        let explicitSummary = ThreadSummary(
            id: "thr-explicit",
            title: "Explicit Composer Thread",
            projectName: "goat",
            machineName: "Studio",
            previewText: "",
            runState: .idle,
            unreadCount: 0,
            isPinned: false,
            machineID: "env-1",
            projectID: "proj-default-codex",
            providerID: nil
        )
        let snapshot = WorkspaceSnapshot(
            accountInitials: "J",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: [unknownSummary, explicitSummary],
            inboxItems: [],
            librarySections: []
        )
        let client = PreviewGoatCoreClient(snapshot: snapshot, page2Threads: [], messagesByThreadID: [:])
        client.composerConfigByThreadID["thr-unknown"] = ComposerConfiguration() // placeholder modelID == "default", providerInstanceID == nil
        client.composerConfigByThreadID["thr-explicit"] = ComposerConfiguration(
            modelID: "claude-opus-4-6",
            modelLabel: "Claude Opus 4.6",
            providerInstanceID: "claude-1",
            effort: .high
        )

        // Unknown thread provider must fail closed (nil), never guessing from project default or placeholder "default" model.
        let resolvedUnknown = await ThreadAIProvider.find(threadID: "env-1::thr-unknown", computerID: "env-1", client: client)
        XCTAssertNil(resolvedUnknown, "Unknown thread provider must fail closed instead of falling back to project default")

        // Thread with explicit composerConfig resolves its own provider cleanly.
        let resolvedExplicit = await ThreadAIProvider.find(threadID: "env-1::thr-explicit", computerID: "env-1", client: client)
        XCTAssertEqual(resolvedExplicit, ThreadAIProvider(computerID: "env-1", driver: "claude-1"))
    }

    func testP0_4_IncomingShareRejectsHEICSymlinkAndOversizedOnDiskAndAcceptsRawPath() async throws {
        let heicData = try makeSolidImageData(width: 120, height: 90, type: .heic)
        let realURL = tempDir.appendingPathComponent("real-photo.heic")
        try heicData.write(to: realURL)

        // 1. Symlink to a HEIC file must be rejected (no symlink escape).
        let symlinkURL = tempDir.appendingPathComponent("link-photo.heic")
        try FileManager.default.createSymbolicLink(at: symlinkURL, withDestinationURL: realURL)
        let attachmentsDir = tempDir.appendingPathComponent("attachments", isDirectory: true)
        do {
            _ = try await buildIncomingShareDraft(
                id: "share-symlink",
                createdAtMs: 1_700_000_000_000,
                payloads: [IncomingSharePayload(shareType: .image, value: symlinkURL.absoluteString, mimeType: "image/heic", originalName: "link-photo.heic")],
                fileReader: LocalIncomingShareFileReader(ownedDirectories: [tempDir], attachmentsDirectoryURL: attachmentsDir)
            )
            XCTFail("Symlinked HEIC must be rejected")
        } catch let error as IncomingShareError {
            XCTAssertTrue(error.localizedDescription.contains("Could not read"), "Unexpected error: \(error)")
        }

        // 2. Oversized file on disk with sizeBytes == nil must be rejected before ImageIO decoding.
        let oversizedURL = tempDir.appendingPathComponent("oversized.heic")
        FileManager.default.createFile(atPath: oversizedURL.path, contents: nil)
        let handle = try FileHandle(forWritingTo: oversizedURL)
        try handle.truncate(atOffset: UInt64(IncomingShareCopy.fileByteLimit + 1024))
        try handle.close()
        do {
            _ = try await buildIncomingShareDraft(
                id: "share-oversized",
                createdAtMs: 1_700_000_000_000,
                payloads: [IncomingSharePayload(shareType: .image, value: oversizedURL.absoluteString, mimeType: "image/heic", originalName: "oversized.heic", sizeBytes: nil)],
                fileReader: LocalIncomingShareFileReader(ownedDirectories: [tempDir], attachmentsDirectoryURL: attachmentsDir)
            )
            XCTFail("HEIC over 50 MB on disk must be rejected even when sizeBytes is nil")
        } catch let error as IncomingShareError {
            XCTAssertTrue(error.localizedDescription.contains("50 MB"), "Expected 50 MB limit warning, got: \(error)")
        }

        // 3. Raw leading-'/' path (without file:// scheme) must succeed and transcode to JPEG vision image.
        let rawPathDraft = try await buildIncomingShareDraft(
            id: "share-raw-path",
            createdAtMs: 1_700_000_000_000,
            payloads: [IncomingSharePayload(shareType: .image, value: realURL.path, mimeType: "image/heic", originalName: "real-photo.heic")],
            fileReader: LocalIncomingShareFileReader(ownedDirectories: [], attachmentsDirectoryURL: attachmentsDir)
        )
        XCTAssertEqual(rawPathDraft.attachments.count, 1)
        XCTAssertEqual(rawPathDraft.attachments.first?.type, "image")
        XCTAssertTrue(["image/jpeg", "image/png"].contains(rawPathDraft.attachments.first?.mimeType ?? ""))
    }

    func testP0_4_ShareSourceFileTruncatedFtypBoxDoesNotScanPastBoxSize() {
        var bytes = Data([0x00, 0x00, 0x00, 0x0C]) // boxSize = 12 (no compatible brands inside ftyp)
        bytes.append(contentsOf: "ftyp".utf8)
        bytes.append(contentsOf: "isom".utf8)
        bytes.append(contentsOf: [0x00, 0x00, 0x00, 0x00]) // next box bytes
        bytes.append(contentsOf: "heic".utf8) // outside ftyp box
        XCTAssertNil(ShareSourceFile.imageFormat(of: bytes), "Must not scan compatible brands past ftyp boxSize")
    }

    // MARK: - Helpers

    private func makeNoisyImageData(width: Int, height: Int, type: UTType) throws -> Data {
        let bytesPerRow = width * 4
        var pixels = [UInt8](repeating: 0, count: bytesPerRow * height)
        var state: UInt64 = 0x1234_5678_9ABC_DEF0
        for i in stride(from: 0, to: pixels.count, by: 4) {
            state = state &* 6364136223846793005 &+ 1
            pixels[i] = UInt8((state >> 24) & 0xFF)
            pixels[i + 1] = UInt8((state >> 32) & 0xFF)
            pixels[i + 2] = UInt8((state >> 40) & 0xFF)
            pixels[i + 3] = 255
        }
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let provider = CGDataProvider(data: Data(pixels) as CFData),
              let cgImage = CGImage(
                  width: width,
                  height: height,
                  bitsPerComponent: 8,
                  bitsPerPixel: 32,
                  bytesPerRow: bytesPerRow,
                  space: colorSpace,
                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                  provider: provider,
                  decode: nil,
                  shouldInterpolate: false,
                  intent: .defaultIntent
              ) else {
            throw NSError(domain: "Wave2Batch1P0RegressionTests", code: 3)
        }
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else {
            throw NSError(domain: "Wave2Batch1P0RegressionTests", code: 4)
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest))
        return data as Data
    }

    private func makeSolidImageData(width: Int, height: Int, type: UTType) throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else {
            throw NSError(domain: "Wave2Batch1P0RegressionTests", code: 1)
        }
        ctx.setFillColor(CGColor(red: 0.2, green: 0.5, blue: 0.8, alpha: 1.0))
        ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let cgImage = try XCTUnwrap(ctx.makeImage())
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else {
            throw NSError(domain: "Wave2Batch1P0RegressionTests", code: 2)
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest))
        return data as Data
    }
}
