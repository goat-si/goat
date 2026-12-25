import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class M3IntiOSRealHubTests: XCTestCase {
    private func buildSamplePenQrV2Base64URL(
        relay: String = "wss://158-180-76-7.sslip.io",
        directIPv4: [UInt8] = [100, 64, 1, 9],
        directPort: UInt16 = 47021,
        expiresAt: UInt32 = UInt32(Date().timeIntervalSince1970) + 600
    ) -> String {
        var bytes: [UInt8] = [2] // v2
        bytes.append(contentsOf: Array(repeating: 0x11, count: 16)) // nodeId (16 bytes -> 26 base32 chars)
        bytes.append(contentsOf: Array(repeating: 0x22, count: 32)) // serverNoisePub
        bytes.append(contentsOf: Array(repeating: 0x33, count: 32)) // secret (32 bytes)
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relayASCII = Array(relay.utf8)
        bytes.append(1) // 1 relay
        bytes.append(UInt8(relayASCII.count))
        bytes.append(contentsOf: relayASCII)
        bytes.append(1) // 1 direct addr
        bytes.append(4) // IPv4
        bytes.append(contentsOf: directIPv4)
        bytes.append(UInt8((directPort >> 8) & 0xFF))
        bytes.append(UInt8(directPort & 0xFF))
        return Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    func testPairingLinkParserDecodesPenQrV2AndRejectsSmugglingAndEmptyAllowlist() throws {
        let b64 = buildSamplePenQrV2Base64URL()
        let link = "goat2://pair?pen=\(b64)"
        let parsed = try PairingLinkParser.parse(link)
        guard case .penQR(let qr) = parsed else {
            return XCTFail("Expected .penQR")
        }
        XCTAssertEqual(qr.version, 2)
        XCTAssertEqual(qr.relays, ["wss://158-180-76-7.sslip.io"])
        XCTAssertEqual(qr.direct, ["100.64.1.9:47021"])
        XCTAssertEqual(qr.inferredRouteKind, .tailscaleDirect)
        // Must be unpadded Base64URL for Rust `decode_b64url` (`URL_SAFE_NO_PAD`)!
        XCTAssertFalse(qr.serverNoisePubB64.contains("="))
        XCTAssertFalse(qr.serverNoisePubB64.contains("+"))
        XCTAssertFalse(qr.serverNoisePubB64.contains("/"))
        XCTAssertFalse(qr.secretB64.contains("="))

        // Fail closed on empty compiled relay allowlist!
        XCTAssertThrowsError(try PairingLinkParser.parse(link, compiledRelays: []))
        // Reject scheme smuggling inside `url=`!
        XCTAssertThrowsError(try PairingLinkParser.parse("goat2://host?url=file:///etc/passwd"))
        XCTAssertThrowsError(try PairingLinkParser.parse("goat2://host?url=javascript:alert(1)"))
        // Reject public domain starting with `fd` over cleartext HTTP (IPv6 ULA check requires `:`)!
        XCTAssertThrowsError(try PairingLinkParser.parse("http://fd-evil.com/pair"))
        // Allow localhost / LAN / Tailscale HTTP
        XCTAssertNoThrow(try PairingLinkParser.parse("http://100.64.1.9:8787/pair#token=abc%26def"))
    }

    func testAllFivePriorityRealHubPathsEndToEnd() async throws {
        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain)
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)

        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_bots":
                return (true, "{\"bots\":[{\"id\":\"bot-1\",\"name\":\"Builder\",\"status\":\"idle\"}]}", nil)
            case "read_page":
                return (true, "{\"lines\":[{\"seq\":7,\"type\":\"user\",\"text\":\"hello\"},{\"seq\":8,\"type\":\"assistant\",\"text\":\"hi there\"}]}", nil)
            default:
                return (true, "{\"ok\":true}", nil)
            }
        }

        // Path 1: Pairing over Pen QR v2 -> POST /api/pen/pair (`name`/`platform`/`appVersion`, no raw `signPub`) ->
        // GET /api/pen/pair/result (204 -> 200 without `status`) -> async socket connected -> canonical `subscribe_*`!
        final class PollCounter: @unchecked Sendable {
            private let lock = NSLock()
            private var count = 0
            func next() -> Int { lock.withLock { count += 1; return count } }
        }
        let pollCounter = PollCounter()
        bridge.pairHttpResponder = { method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            if pollCounter.next() == 1 { return PenPairingHttpResponse(status: 204, bodyText: "") }
            return PenPairingHttpResponse(status: 200, bodyText: "{\"deviceId\":\"dev-1\",\"environmentId\":\"env-mbp\",\"label\":\"MacBook Pro\"}")
        }
        let qrURL = "goat2://pair?pen=\(buildSamplePenQrV2Base64URL())"
        let machine = try await client.pairMachine(input: .qrPayload(qrURL))
        await client.waitForDrainIdle()
        XCTAssertEqual(machine.id, "env-mbp")
        XCTAssertEqual(machine.name, "MacBook Pro")
        let postCall = try XCTUnwrap(bridge.pairHttpCalls.first(where: { $0.method == "POST" }))
        XCTAssertEqual(postCall.path, "/api/pen/pair")
        XCTAssertTrue(postCall.body?.contains("\"name\"") == true)
        XCTAssertTrue(postCall.body?.contains("\"appVersion\"") == true)
        XCTAssertFalse(postCall.body?.contains("\"signPub\"") == true)
        XCTAssertTrue(bridge.pairHttpCalls.contains(where: { $0.method == "GET" && $0.path == "/api/pen/pair/result" }))
        XCTAssertEqual(bridge.openedSockets.count, 1)
        XCTAssertEqual(bridge.openedSockets[0].localSignKeyB64, "")
        XCTAssertEqual(bridge.openedSockets[0].service, "goat2")
        XCTAssertEqual(bridge.openedSockets[0].wsPath, "/ws")
        bridge.sayHello(environmentID: "env-mbp", socketID: bridge.openedSockets[0].socketID)
        await client.waitForDrainIdle()
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_cards" }))
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_inbox" }))

        // Path 2: Thread list (hot-shell cards) + Inbox population from authoritative live `HostFrame::Inbox` (#6664)
        bridge.shellCards = [
            NativeShellCardRecord(
                environmentID: "env-mbp", threadID: "thr-1", title: "Real Hub Thread",
                projectName: "goat", previewText: "Latest output", status: "running",
                running: true, needsYou: false, archived: false, pinned: true,
                ownedAgent: true, unreadCount: 2, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000)
            ),
        ]
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: bridge.openedSockets[0].socketID,
            rawJSON: """
            {"type":"inbox","subId":"sub-inbox","items":[
              {"id":"req-approve-1","source":"pending_request","kind":"approval","title":"Approve git push","context":"Push to origin","status":"open","createdAt":"2026-12-19T02:48:30Z","pending":{"threadId":"thr-1","requestId":"req-approve-1","approval":{"kind":"command","prompt":"git push"}}}
            ]}
            """
        )
        // Phones may not call `list_bots` for the paired host; its bots arrive on `subscribe_cards`.
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: bridge.openedSockets[0].socketID,
            rawJSON: #"{"type":"bot_changed","bot":{"botId":"bot-1","name":"Builder","role":"main","purpose":"Helper"}}"#
        )
        let ws = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "list_bots" })
        XCTAssertEqual(ws.threads.count, 1)
        XCTAssertEqual(ws.threads[0].id, "env-mbp::thr-1")
        XCTAssertEqual(ws.threads[0].machineID, "env-mbp")
        XCTAssertEqual(ws.inboxItems.count, 1)
        XCTAssertEqual(ws.inboxItems[0].machineID, "env-mbp")
        XCTAssertEqual(ws.needsYouCount, 1)
        XCTAssertEqual(ws.bots.count, 1)

        // Path 3: Thread feed (`read_page` sends `before`, projects `lines` + active Markdown tail)
        bridge.markdownOverride = "Streaming delta..."
        let detail = try await client.loadThreadDetail(threadID: "env-mbp::thr-1", machineID: "env-mbp")
        XCTAssertEqual(detail.messages.count, 3)
        XCTAssertEqual(detail.messages[0].body, "hello")
        XCTAssertEqual(detail.messages[2].body, "Streaming delta...")
        let readPageRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "read_page" }))
        XCTAssertTrue(readPageRPC.paramsJSON.contains("\"before\":9007199254740991"))

        // Path 4: Send-first outbox + `send_input` with canonical `InputMode` + outbox ack on delivery + `cancel_queued`
        _ = try await client.sendMessage(
            threadID: "env-mbp::thr-1",
            text: "ship it",
            attachments: [],
            configuration: ComposerConfiguration(interactionMode: .plan)
        )
        let sendRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "send_input" }))
        XCTAssertTrue(sendRPC.paramsJSON.contains("\"mode\":\"collect\""))
        XCTAssertTrue(bridge.outboxEntries.isEmpty, "Delivered send_input must ack outbox entry so no stuck Queued row remains")
        let queued = try await client.queueOutboxMessage(
            threadID: "env-mbp::thr-1",
            text: "queued draft",
            attachments: []
        )
        // The host never received this message, so removing it is local.
        try await client.cancelOutboxMessage(entryID: queued.id)
        XCTAssertTrue(bridge.outboxEntries.isEmpty)
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "cancel_queued" })
        // An input the host has queued is cancelled on the host.
        try await client.cancelHostQueuedInput(threadID: "env-mbp::thr-1", machineID: "env-mbp", inputID: "in-host-1")
        let cancelRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "cancel_queued" }))
        XCTAssertTrue(cancelRPC.paramsJSON.contains("\"inputId\":\"in-host-1\""))
        XCTAssertTrue(cancelRPC.paramsJSON.contains("\"threadId\":\"thr-1\""))

        // Path 5: Inbox resolve_request (`outcome` + `threadId`), snooze_thread (RFC3339 `snoozedUntil`), mark_read (`seq`)
        try await client.resolveDecision(decisionID: "req-approve-1", action: .approve)
        let resolveRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "resolve_request" }))
        XCTAssertTrue(resolveRPC.paramsJSON.contains("\"outcome\":\"accept\""))
        XCTAssertTrue(resolveRPC.paramsJSON.contains("\"threadId\":\"thr-1\""))

        try await client.snoozeInboxItem(itemID: "req-approve-1", durationLabel: "1h")
        let snoozeRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "snooze_thread" }))
        XCTAssertTrue(snoozeRPC.paramsJSON.contains("\"snoozedUntil\""))
        XCTAssertFalse(snoozeRPC.paramsJSON.contains("\"duration\""))

        try await client.markInboxItemRead(itemID: "req-approve-1")
        let markReadRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "mark_read" }))
        XCTAssertTrue(markReadRPC.paramsJSON.contains("\"seq\":8"))

        // M4-A closed wire schemas + fire-and-forget `terminal_input` + `subscribe_terminal` + `pull_request_submit_review`
        _ = try await client.loadDiffSnapshot(threadID: "env-mbp::thr-1", scope: .workingTree)
        let diffRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "vcs_diff" }))
        XCTAssertTrue(diffRPC.paramsJSON.contains("\"scope\":\"uncommitted\""))

        _ = try await client.loadDiffFile(threadID: "env-mbp::thr-1", scope: .workingTree, path: "a.swift")
        let diffFileRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "vcs_diff_file_contents" }))
        XCTAssertTrue(diffFileRPC.paramsJSON.contains("\"changeType\":\"change\""))

        _ = try await client.selectTerminalSession(sessionID: "term-1")
        XCTAssertTrue(bridge.subscribedTopics.contains(where: { $0.topic == "subscribe_terminal" && $0.paramsJSON?.contains("\"terminalId\":\"term-1\"") == true }))

        _ = try await client.sendTerminalInput(sessionID: "term-1", input: "ls\n")
        XCTAssertTrue(bridge.rawFramesSent.contains(where: { $0.text.contains("\"type\":\"terminal_input\"") }))

        // Pull request writes need an absolute workspace folder, which the host's project list provides.
        bridge.emitInboundFrame(
            environmentID: "env-mbp",
            socketID: bridge.openedSockets[0].socketID,
            rawJSON: #"{"type":"projects","projects":[{"id":"p1","title":"goat","workspaceRoot":"/repo/goat"}]}"#
        )
        _ = try await client.performPullRequestAction(prID: "goat-si/goat#6558", action: .approve(expectedHeadSHA: "abc123"))
        let reviewRPC = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_submit_review" }))
        XCTAssertTrue(reviewRPC.paramsJSON.contains("\"verdict\":\"approve\""))
        XCTAssertTrue(reviewRPC.paramsJSON.contains("\"comments\":[]"))
        XCTAssertTrue(client.earlyRPCResponses.isEmpty, "Normal RPC completion must not pollute earlyRPCResponses")
    }

    func testOfflineApprovalEnqueuesOfflineApprovalKindAndDisconnectResubscribes() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (true, "{\"lines\":[]}", nil) }

        _ = try await client.pairMachine(input: .qrPayload("goat2://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        await client.waitForDrainIdle()
        _ = try await client.loadThreadDetail(threadID: "env-mbp::thr-1", machineID: "env-mbp")
        XCTAssertEqual(bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" && $0.paramsJSON?.contains("\"threadId\":\"thr-1\"") == true }.count, 1)

        // Simulate disconnect -> must clear subscribedThreads & enqueue offlineApproval when resolving offline!
        let activeSocketID = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-mbp", socketID: activeSocketID, state: "disconnected", detail: "eof")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        bridge.activityItems = [
            NativeActivityItemRecord(
                id: "req-off-1", environmentID: "env-mbp", threadID: "thr-1",
                title: "Offline approval", summary: "Run cmd", bucket: "needs_you",
                reason: "approval", unread: true, snoozedUntilMs: nil, updatedAtMs: 0
            ),
        ]
        try await client.resolveDecision(decisionID: "req-off-1", action: .approve)
        XCTAssertEqual(bridge.outboxEntries.last?.kind, .offlineApproval)

        // Reconnect and verify thread re-subscribes!
        _ = try await client.reconnectMachine(id: "env-mbp")
        await client.waitForDrainIdle()
        _ = try await client.loadThreadDetail(threadID: "env-mbp::thr-1", machineID: "env-mbp")
        XCTAssertEqual(bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" && $0.paramsJSON?.contains("\"threadId\":\"thr-1\"") == true }.count, 2)
    }

    func testSuspensionParticipantFailsClosedAndPreservesActiveSurface() {
        let bridge = FakeNativeClientBridge()
        let participant = NativeClientSuspensionParticipant(bridge: bridge)
        let threadSurface = NativeClientSurface.thread(environmentID: "env-mbp", threadID: "thr-9")
        participant.recordForegroundSurface(threadSurface)

        bridge.quiesceReport = NativeQuiesceReport(totalOpenConnectionsAfter: 0, safeToSuspend: false)
        participant.quiesceAndClose(generation: 1, deadlineMs: 1500)
        XCTAssertGreaterThanOrEqual(participant.openConnectionCount, 1)

        bridge.throwOnQuiesce = true
        participant.quiesceAndClose(generation: 2, deadlineMs: 1500)
        XCTAssertGreaterThanOrEqual(participant.openConnectionCount, 1)

        bridge.throwOnQuiesce = false
        bridge.quiesceReport = NativeQuiesceReport(totalOpenConnectionsAfter: 0, safeToSuspend: true)
        participant.quiesceAndClose(generation: 3, deadlineMs: 1500)
        XCTAssertEqual(participant.openConnectionCount, 0)

        participant.didBecomeActive()
        XCTAssertEqual(bridge.activeSurfaces.last, threadSurface)
    }

    func testBootstrapDefersSQLiteUntilPostCutoverAndMigratesV0AndOutboxDEK() async throws {
        let keychain = InMemoryKeychainForRealHub()
        // Seed legacy `goat.connections` v0 with `:`/`/` in envID and RN `encodeURIComponent` outbox DEK key.
        let v0JSON = "[{\"environmentId\":\"env:legacy/1\",\"label\":\"Old Mac\"}]"
        let dekKey = LegacyExpoSecureStoreKeys.offlineOutboxDekKey(
            encodedEnvironmentID: LegacyExpoSecureStoreKeys.encodeURIComponent("env:legacy/1")
        )
        XCTAssertEqual(dekKey, "goat.offline-outbox.dek.env%3Alegacy%2F1")
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionsV0,
            valueData: Data(v0JSON.utf8), accessGroup: nil, accessibility: .whenUnlocked
        ))
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: "app:no-auth", logicalKey: dekKey,
            valueData: Data("dek-secret-base64".utf8), accessGroup: nil, accessibility: .whenUnlocked
        ))

        let tempCache = FileManager.default.temporaryDirectory.appendingPathComponent("goat-bootstrap-test-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempCache) }

        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            var count = 0
            func inc() { lock.withLock { count += 1 } }
        }
        let bridgeInits = Counter()
        let provider = MutableProtectedDataProvider(initial: false)
        let gate = ProtectedDataGate(provider: provider)
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempCache,
            bridgeFactory: { _, _, _ in
                bridgeInits.inc()
                return FakeNativeClientBridge()
            }
        )

        // Accessing `coreClient` while locked MUST NOT open SQLite or invoke bridgeFactory!
        let client = bootstrap.coreClient
        XCTAssertEqual(bridgeInits.count, 0)
        do {
            _ = try await client.loadWorkspaceSnapshot()
            XCTFail("Expected cutover gate to block while device is locked")
        } catch {
            XCTAssertEqual(bridgeInits.count, 0)
        }

        // Unlock -> migration succeeds for BOTH `goat.connections` v0 and outbox DEK -> bridge initializes ONCE post-cutover!
        provider.unlock()
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridgeInits.count, 1)
        let state = await bootstrap.currentCutoverMigrationState()
        guard case .completed(let report) = state else {
            return XCTFail("Expected .completed migration state, got \(state)")
        }
        XCTAssertTrue(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.legacyConnectionsV0))
        XCTAssertTrue(report.migratedKeys.contains(dekKey))
        XCTAssertTrue(bootstrap.suspensionCoordinator.isQuiescent)
    }

    func testPreviewGoatCoreClientUsesRealMachineIDOnLaunchBotPrompt() async throws {
        let machine = MachineSummary(
            id: "env-mbp-real-42",
            name: "MacBook Pro Display Name",
            transportLabel: "Tailscale Direct",
            status: .online,
            activeThreadCount: 1
        )
        let bot = BotRosterItem(
            id: "bot-distinct",
            name: "Builder",
            roleSummary: "CI",
            machineID: machine.id,
            activityState: .idle,
            needsYou: false,
            unreadCount: 0,
            activeThreadID: nil
        )
        let customSnapshot = WorkspaceSnapshot(
            accountInitials: "G2",
            activeMachine: machine,
            machines: [machine],
            bots: [bot],
            threads: [],
            inboxItems: [],
            librarySections: []
        )
        let preview = PreviewGoatCoreClient(snapshot: customSnapshot)
        let thread = try await preview.launchBotPrompt(botID: bot.id, prompt: "Check build", modelID: nil)
        XCTAssertEqual(thread.machineID, "env-mbp-real-42")
        XCTAssertEqual(thread.machineID, bot.machineID)
    }

    func testStrictHostIsolationNeverFallsBackToAnotherConnectedMachine() async throws {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        bridge.rpcResponder = { _, _ in (true, "{\"ok\":true}", nil) }

        _ = try await client.pairMachine(input: .qrPayload("goat2://pair?pen=\(buildSamplePenQrV2Base64URL())"))
        do {
            _ = try await client.setThreadPinned(threadID: "env-offline-other::thr-9", isPinned: true)
            XCTFail("Expected environmentOffline for offline host")
        } catch let error as GoatCoreError {
            XCTAssertEqual(error, .environmentOffline(environmentID: "env-offline-other"))
        }
    }
}
