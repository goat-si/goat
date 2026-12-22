import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for Build 12 real-iPhone fixes:
/// - Bug A: Bounded `subscribe_cards` (`projectPage` only when `cursor == nil`, stripped when `cursor != nil`),
///   primary-host-driven `isBotsSyncing` (1 lagging peer out of 20 never traps Bots in syncing),
///   and real `~/.goat2/bots/*.json` profile parsing & projection.
/// - Bug B: Canonical paired `environmentID` mapping in `LiveGoatCoreClientInboxFrames` (no bogus direct wire hop),
///   and machine-scoped Inbox counts + localized filter recovery.
/// - Bug C: Exact RN `lastPromptAt` (no `lastActivityAt`/`updatedAt` fallback), browse-page priority/pinned ordering
///   without settled truncation, preventing settled/woke & unread local subagents from flooding Priority,
///   RN-matched filled launch-group child dots, and cold-start terminal roster cooldown & target discovery.
final class Build12RealPhoneFixesTests: XCTestCase {

    // MARK: - Spy Bridge

    private final class SpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] = []
        private var _rpcHandler: (@Sendable (_ method: String, _ paramsJSON: String) -> (Bool, String?, String?))?

        var subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] {
            lock.withLock { _subscriptions }
        }

        func setRpcHandler(_ handler: (@Sendable (_ method: String, _ paramsJSON: String) -> (Bool, String?, String?))?) {
            lock.withLock { _rpcHandler = handler }
            inner.rpcResponder = { method, params in
                handler?(method, params) ?? (true, "{}", nil)
            }
        }

        func resetSubscriptions() {
            lock.withLock { _subscriptions.removeAll() }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(
            socketID: String, environmentID: String, method: String,
            paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
        ) throws -> String {
            try inner.sendRpcRequest(
                socketID: socketID, environmentID: environmentID, method: method,
                paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(
            socketID: String, environmentID: String, topic: String,
            paramsJSON: String?, cursor: String?
        ) throws {
            lock.withLock { _subscriptions.append((socketID, environmentID, topic, paramsJSON, cursor)) }
            try inner.subscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: topic,
                paramsJSON: paramsJSON, cursor: cursor
            )
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(
            entryID: String, clientRequestID: String, environmentID: String,
            scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
        }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
            inner.setSocketCloseDetailHandler(handler)
        }
        func penHttpUpload(
            request: PenHttpUploadRequest,
            progress: @escaping @Sendable (UInt64, UInt64) -> Void
        ) async throws -> PenHttpUploadResponse {
            try await inner.penHttpUpload(request: request, progress: progress)
        }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse {
            try await inner.penHttpRequest(request: request)
        }
        func penHttpUploadBytes(request: PenHttpRequest, body: Data) async throws -> PenHttpUploadResponse {
            try await inner.penHttpUploadBytes(request: request, body: body)
        }
        func penHttpFetchData(request: PenHttpRequest, maxBytes: UInt64) async throws -> PenHttpBinaryResponse {
            try await inner.penHttpFetchData(request: request, maxBytes: maxBytes)
        }
        func registerPushDevice(
            noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String,
            platform: String, pushToken: String, environment: String, entitlement: String, timeoutMs: UInt64
        ) throws {}
        func unregisterPushDevice(
            noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String,
            entitlement: String, timeoutMs: UInt64
        ) throws {}
    }

    private func makeMachineRecord(envID: String, nodeID: String, name: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: nodeID,
            displayName: name,
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "\(nodeID).local",
            routeKindRaw: "penRelay"
        )
    }

    private func makeClient(
        bridge: SpyBridge,
        machines: [PersistedPairedMachineRecord],
        activeID: String? = nil
    ) -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(
            backend: InMemoryKeychainBackend(),
            accessGroup: "test.b12.realphone.\(UUID().uuidString)"
        )
        store.savePairedMachines(machines)
        if let activeID {
            store.saveActiveMachineID(activeID)
        }
        return LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
    }

    // MARK: - Bug A.1: Bounded subscribe_cards bootstrap + cursor/projectPage protocol invariant

    func testBugA1_SubscribeCardsInitialIncludesProjectPageAndStripsWhenCursorPresent() async throws {
        let bridge = SpyBridge()
        let envID = "11111111-2222-3333-4444-555555555555"
        let client = makeClient(
            bridge: bridge,
            machines: [makeMachineRecord(envID: envID, nodeID: "mbp-node-01", name: "jun's MacBook Pro")]
        )

        client.emitInitialHostSubscriptions(environmentID: envID, socketID: "sock-1")

        let initialCardsSub = try XCTUnwrap(
            bridge.subscriptions.first(where: { $0.envID == envID && $0.topic == "subscribe_cards" }),
            "Initial host connect must emit subscribe_cards"
        )
        XCTAssertNil(initialCardsSub.cursor)
        let initialParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(initialCardsSub.paramsJSON))
        XCTAssertEqual(initialParams["includeRemote"] as? Bool, true)
        let projectPage = try XCTUnwrap(
            initialParams["projectPage"] as? [String: Any],
            "Initial subscribe_cards with cursor == nil must include bounded projectPage bootstrap"
        )
        XCTAssertEqual(projectPage["kind"] as? String, "initial")
        XCTAssertEqual(projectPage["sort"] as? String, "settled")
        XCTAssertEqual(projectPage["launchChildren"] as? Bool, true)

        // Protocol invariant (`crates/goat2-host-ws/src/ws/connection/dispatch.rs:39`):
        // When `cursor` (`after`) is non-nil, `projectPage` MUST be stripped before calling `bridge.subscribeTopic`.
        // Use a valid `CardCursor` JSON object string (required by Rust `parse_structured_cursor_object`).
        let validCursorJSON = #"{"epoch":"e1","cardSeq":4200}"#
        let scopeID = "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)\(envID)"
        let registered = try client.frames.rpcSession.registerSubscription(
            scopeID: scopeID,
            environmentID: envID,
            socketID: "sock-1",
            topic: "subscribe_cards",
            paramsJSON: initialCardsSub.paramsJSON,
            cursor: validCursorJSON
        )
        XCTAssertEqual(registered.cursor, validCursorJSON)
        XCTAssertNil(
            LiveGoatCoreClientProjections.parseJSONObject(registered.paramsJSON)?["projectPage"],
            "registerSubscription must store and return sanitized paramsJSON without projectPage when cursor is present"
        )
        bridge.resetSubscriptions()
        client.emitInitialHostSubscriptions(environmentID: envID, socketID: "sock-2")

        let replayedCardsSub = try XCTUnwrap(
            bridge.subscriptions.first(where: { $0.envID == envID && $0.topic == "subscribe_cards" })
        )
        XCTAssertEqual(replayedCardsSub.cursor, validCursorJSON)
        let replayedParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(replayedCardsSub.paramsJSON))
        XCTAssertEqual(replayedParams["includeRemote"] as? Bool, true)
        XCTAssertNil(
            replayedParams["projectPage"],
            "Replayed subscribe_cards with non-nil cursor MUST strip projectPage so host never rejects with bad_frame"
        )

        // Inline `options.known` or `after` inside paramsJSON must also strip `projectPage`.
        let withKnown = LiveGoatCoreClientProjections.encodeJSON([
            "includeRemote": true,
            "projectPage": ["kind": "initial", "sort": "settled"],
            "options": ["known": ["epoch": "e1", "cards": []]],
        ])
        let sanitizedKnown = LiveGoatCoreClient.sanitizedSubscriptionParamsJSON(
            topic: "subscribe_cards",
            paramsJSON: withKnown,
            cursor: nil
        )
        XCTAssertNil(LiveGoatCoreClientProjections.parseJSONObject(sanitizedKnown)?["projectPage"])
    }

    // MARK: - Bug A.2: 1 lagging peer out of 20 must not block isBotsSyncing + real bot profile shape

    func testBugA2_OneSlowPeerOutOf20DoesNotTrapIsBotsSyncingAndRealBotProfilesRender() async throws {
        let bridge = SpyBridge()
        var machines: [PersistedPairedMachineRecord] = []
        for idx in 1...20 {
            let envID = String(format: "00000000-0000-0000-0000-%012d", idx)
            machines.append(makeMachineRecord(envID: envID, nodeID: "node-\(idx)", name: idx == 1 ? "jun's MacBook Pro" : "Peer \(idx)"))
        }
        let primaryEnvID = machines[0].environmentID
        let client = makeClient(bridge: bridge, machines: machines, activeID: primaryEnvID)
        client.lock.withLock {
            for (i, m) in machines.enumerated() {
                client.socketIDByEnv[m.environmentID] = "sock-\(i + 1)"
                client.connectionStatusByEnv[m.environmentID] = .online
            }
        }

        // Before primary catches up, isBotsSyncing is true while bots are empty.
        let syncingSnap = client.buildWorkspaceSnapshot(shellCards: [], allowSyncShellCardsFFI: false, allowSyncShellSummaryFFI: false)
        XCTAssertTrue(syncingSnap.isBotsSyncing)

        // Primary host finishes cards_caught_up with 0 bots while Peer 20 is still pending -> MUST NOT stay stuck syncing!
        client.frames.handleInboundFrame(
            environmentID: primaryEnvID,
            socketID: "sock-1",
            rawJSON: #"{"type":"cards_caught_up","subId":"s1","cursor":{"epoch":"e1","cardSeq":10}}"#,
            machineNameLookup: { $0 }
        )
        let readyEmptySnap = client.buildWorkspaceSnapshot(shellCards: [], allowSyncShellCardsFFI: false, allowSyncShellSummaryFFI: false)
        XCTAssertFalse(
            readyEmptySnap.isBotsSyncing,
            "Once active/primary connected host finishes botsSnapshotReady, 19 lagging peers must NOT trap isBotsSyncing"
        )

        // Real `~/.goat2/bots/*.json` shapes (`botId`, no `id` key) stream via `bot_changed`.
        let realBotPayloads: [String] = [
            #"{"type":"bot_changed","subId":"s1","bot":{"botId":"goat","name":"GOAT","purpose":"Main assistant","role":"main","sessionThreadId":"thr-bot-main","chatTabs":[{"threadId":"thr-tab-1"}],"face":{"preset":"default"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"},"modelChosenBy":"user"}}"#,
            #"{"type":"bot_changed","subId":"s1","bot":{"botId":"bot-irene","name":"아이린","purpose":"리서치 전담","role":"member","sessionThreadId":"thr-bot-irene","chatTabs":[],"face":{"preset":"velvet"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"},"modelChosenBy":"user"}}"#,
            #"{"type":"bot_changed","subId":"s1","bot":{"botId":"bot-shuffle","name":"셔플","purpose":"운영 자동화","role":"member","sessionThreadId":"thr-bot-shuffle","chatTabs":[],"face":{"preset":"slate"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"},"modelChosenBy":"user"}}"#,
            #"{"type":"bot_changed","subId":"s1","bot":{"botId":"bot-new-1","name":"New bot","purpose":"","role":"member","sessionThreadId":"thr-bot-new1","chatTabs":[],"face":{"preset":"default"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"},"modelChosenBy":"auto"}}"#,
            #"{"type":"bot_changed","subId":"s1","bot":{"botId":"bot-new-2","name":"New bot 2","purpose":"","role":"member","sessionThreadId":"thr-bot-new2","chatTabs":[],"face":{"preset":"default"},"defaultModelSelection":{"instanceId":"codex","model":"gpt-5"},"modelChosenBy":"auto"}}"#,
        ]
        for payload in realBotPayloads {
            client.frames.handleInboundFrame(environmentID: primaryEnvID, socketID: "sock-1", rawJSON: payload, machineNameLookup: { $0 })
        }
        let populatedSnap = client.buildWorkspaceSnapshot(shellCards: [], allowSyncShellCardsFFI: false, allowSyncShellSummaryFFI: false)
        XCTAssertEqual(populatedSnap.bots.count, 5)
        XCTAssertEqual(populatedSnap.bots.first?.id, "goat", "Main bot must sort first")
        XCTAssertFalse(populatedSnap.isBotsSyncing)
        let body = BotsBodyState.resolve(BotsBodyInput(
            phase: .loaded,
            hasSnapshot: true,
            machineCount: populatedSnap.machines.count,
            onlineCount: populatedSnap.machines.onlineCount,
            activeMachineName: populatedSnap.activeMachine?.name,
            activeMachineOnline: true,
            retryPossible: true,
            botsCount: populatedSnap.bots.count,
            isBotsSyncing: populatedSnap.isBotsSyncing
        ))
        XCTAssertEqual(body, .roster(strip: nil))
    }

    // MARK: - Bug B.1 & B.2: Canonical paired environmentID in Inbox + consistent machine-scoped counts/recovery

    func testBugB1_InboxMapsLocalNodeIDToCanonicalPairedEnvIDAndOmitsBogusDirectWireHop() throws {
        let frames = LiveGoatCoreClientFrames()
        let pairedEnvID = "7e3a1111-2222-3333-4444-555555555555"
        let hostLocalNodeID = "node-mbp-local-99"
        let peerNodeID = "node-studio-peer-77"

        // Simulate `phone_hello` registering the host's local nodeId for this paired transport.
        frames.handleInboundFrame(
            environmentID: pairedEnvID,
            socketID: "sock-mbp",
            rawJSON: #"{"type":"phone_hello","environmentId":"\#(pairedEnvID)","nodeId":"\#(hostLocalNodeID)","label":"jun's MacBook Pro"}"#,
            machineNameLookup: { _ in "jun's MacBook Pro" }
        )
        // Also ensure paired env itself is recorded.
        frames.catalog.recordLocalNodeID(pairedEnvID, forTransport: pairedEnvID)

        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "ask-1",
              "status": "open",
              "source": "pending_request",
              "kind": "approval",
              "title": "Run build",
              "machine": { "nodeId": "\(hostLocalNodeID)", "name": "jun's MacBook Pro" },
              "pending": { "threadId": "thr-1", "requestId": "req-1", "approval": { "prompt": "Allow?" } }
            },
            {
              "id": "ask-2",
              "status": "open",
              "source": "pending_request",
              "kind": "question",
              "title": "Choose target",
              "machine": { "nodeId": "\(hostLocalNodeID)", "name": "jun's MacBook Pro" },
              "pending": { "threadId": "thr-2", "requestId": "req-2", "questions": [{ "id": "q1", "question": "Which one?" }] }
            },
            {
              "id": "ask-3",
              "status": "open",
              "source": "decision",
              "kind": "decision",
              "title": "Ship Build 12?",
              "machine": { "nodeId": "\(hostLocalNodeID)", "name": "jun's MacBook Pro" },
              "pending": { "threadId": "thr-3", "requestId": "req-3" },
              "options": [{ "id": "yes", "label": "Yes" }]
            },
            {
              "id": "ask-peer-1",
              "status": "open",
              "source": "pending_request",
              "kind": "approval",
              "title": "Relayed peer approval",
              "machine": { "nodeId": "\(peerNodeID)", "name": "mac-studio" },
              "pending": { "threadId": "thr-peer", "requestId": "req-peer", "approval": { "prompt": "Allow peer?" } }
            }
          ]
        }
        """
        frames.handleInboundFrame(
            environmentID: pairedEnvID,
            socketID: "sock-mbp",
            rawJSON: inboxFrame,
            machineNameLookup: { _ in "jun's MacBook Pro" }
        )

        let allItems = frames.liveInboxItems()
        XCTAssertEqual(allItems.count, 4)

        let mbpMachine = MachineSummary(id: pairedEnvID, name: "jun's MacBook Pro", transportLabel: "Pen", status: .online, activeThreadCount: 3)
        let peerMachine = MachineSummary(id: peerNodeID, name: "mac-studio", transportLabel: "Pen", status: .online, activeThreadCount: 1)

        // Filtering by canonical paired environmentID MUST return all 3 local items (not 0 / "No matching requests"!).
        let mbpFiltered = inboxFilteredQueue(items: allItems, machines: [mbpMachine, peerMachine], machineID: pairedEnvID, kindID: "all")
        XCTAssertEqual(mbpFiltered.count, 3, "Local host inbox items with machine.nodeId must canonicalize to paired environmentID")
        XCTAssertTrue(mbpFiltered.allSatisfy { $0.machineID == pairedEnvID })

        // Direct paired host items must NOT retain a bogus remoteMachineNodeID wire hop.
        let localMeta = try XCTUnwrap(frames.inboxResolutionMeta(for: "ask-1"))
        XCTAssertNil(localMeta.remoteMachineNodeID, "Direct paired host inbox item must omit remoteMachineNodeID wire hop")

        // Relayed peer item MUST preserve its remoteMachineNodeID for resolve_request routing.
        let peerMeta = try XCTUnwrap(frames.inboxResolutionMeta(for: "ask-peer-1"))
        XCTAssertEqual(peerMeta.remoteMachineNodeID, peerNodeID)
        XCTAssertEqual(allItems.first(where: { $0.id == "ask-peer-1" })?.machineID, peerNodeID)
    }

    func testBugB2_InboxMachineScopedCountsAndKoreanRecoveryLabelsStayConsistent() throws {
        let mbp = MachineSummary(id: "env-mbp", name: "jun's MacBook Pro", transportLabel: "Pen", status: .online, activeThreadCount: 3)
        let studio = MachineSummary(id: "env-studio", name: "mac-studio", transportLabel: "Pen", status: .online, activeThreadCount: 0)
        let items = [
            InboxDecisionItem(id: "i1", threadID: "env-mbp::t1", kind: .approval, title: "A1", summary: "S1", requiresBiometricApproval: false, machineID: "env-mbp"),
            InboxDecisionItem(id: "i2", threadID: "env-mbp::t2", kind: .userInput, title: "Q1", summary: "S2", requiresBiometricApproval: false, machineID: "env-mbp"),
            InboxDecisionItem(id: "i3", threadID: "env-mbp::t3", kind: .decision, title: "D1", summary: "S3", requiresBiometricApproval: false, machineID: "env-mbp"),
        ]

        let scopedStudio = inboxMachineScopedQueue(items: items, machines: [mbp, studio], machineID: "env-studio")
        XCTAssertTrue(scopedStudio.isEmpty, "Machine-scoped queue for a machine with 0 items must be empty")

        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")
        let machineRecoveryKO = inboxNoMatchRecoveryAction(machineFilter: "env-studio", machineScopedCount: 0, kindFilter: .all, locale: ko)
        XCTAssertEqual(machineRecoveryKO.buttonTitle, "모든 기기 보기")
        XCTAssertTrue(machineRecoveryKO.clearsMachineFilter)

        let kindRecoveryKO = inboxNoMatchRecoveryAction(machineFilter: "env-mbp", machineScopedCount: 3, kindFilter: .secret, locale: ko)
        XCTAssertEqual(kindRecoveryKO.buttonTitle, "필터 초기화")
        XCTAssertFalse(kindRecoveryKO.clearsMachineFilter)

        let machineRecoveryEN = inboxNoMatchRecoveryAction(machineFilter: "env-studio", machineScopedCount: 0, kindFilter: .all, locale: en)
        XCTAssertEqual(machineRecoveryEN.buttonTitle, "Show all machines")

        let sourceURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox/InboxTabView.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        XCTAssertTrue(
            source.contains("inboxMachineScopedQueue("),
            "InboxTabView must compute machine-scoped counts/chips when machineFilter is active"
        )
        XCTAssertTrue(
            source.contains("inboxNoMatchRecoveryAction("),
            "InboxTabView no-match card must offer a localized filter recovery action button"
        )
    }

    // MARK: - Bug C.1: Exact RN lastPromptAt without lastActivityAt / updatedAt fallback

    func testBugC1_LastPromptAtMatchesRNAndNeverFallsBackToLastActivityOrUpdatedAt() throws {
        let frames = LiveGoatCoreClientFrames()
        let envID = "env-prompt"
        let payload = """
        {
          "type": "cards_changed",
          "cards": [
            {
              "id": "thr-authored",
              "kind": "user",
              "title": "User authored",
              "status": "idle",
              "createdAt": "2026-12-20T01:00:00Z",
              "latestUserAuthoredMessageAt": "2026-12-20T02:00:00Z",
              "latestUserMessageAt": "2026-12-20T09:00:00Z",
              "lastActivityAt": "2026-12-20T12:00:00Z",
              "updatedAt": "2026-12-20T12:00:00Z",
              "appliedSeq": 5,
              "cardSeq": 1
            },
            {
              "id": "thr-agent-null-authored",
              "kind": "user",
              "title": "Agent woke only",
              "status": "idle",
              "createdAt": "2026-12-20T01:30:00Z",
              "latestUserAuthoredMessageAt": null,
              "latestUserMessageAt": "2026-12-20T10:00:00Z",
              "lastActivityAt": "2026-12-20T12:00:00Z",
              "updatedAt": "2026-12-20T12:00:00Z",
              "appliedSeq": 6,
              "cardSeq": 2
            },
            {
              "id": "thr-legacy-no-authored-key",
              "kind": "user",
              "title": "Legacy host",
              "status": "idle",
              "createdAt": "2026-12-20T01:00:00Z",
              "latestUserMessageAt": "2026-12-20T03:00:00Z",
              "lastActivityAt": "2026-12-20T12:00:00Z",
              "updatedAt": "2026-12-20T12:00:00Z",
              "appliedSeq": 7,
              "cardSeq": 3
            },
            {
              "id": "thr-created-only",
              "kind": "user",
              "title": "Created only",
              "status": "idle",
              "createdAt": "2026-12-20T01:15:00Z",
              "lastActivityAt": "2026-12-20T12:00:00Z",
              "updatedAt": "2026-12-20T12:00:00Z",
              "appliedSeq": 8,
              "cardSeq": 4
            }
          ]
        }
        """
        frames.handleInboundFrame(environmentID: envID, socketID: "s1", rawJSON: payload, machineNameLookup: { _ in "MBP" })

        let byRaw = Dictionary(uniqueKeysWithValues: frames.liveThreads().map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) })
        let expectedAuthored = try XCTUnwrap(RFC3339FastParser.parseEpochMs("2026-12-20T02:00:00Z"))
        let expectedNullAuthored = try XCTUnwrap(RFC3339FastParser.parseEpochMs("2026-12-20T01:30:00Z"))
        let expectedLegacy = try XCTUnwrap(RFC3339FastParser.parseEpochMs("2026-12-20T03:00:00Z"))
        let expectedCreatedOnly = try XCTUnwrap(RFC3339FastParser.parseEpochMs("2026-12-20T01:15:00Z"))

        XCTAssertEqual(Int64((byRaw["thr-authored"]?.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000), expectedAuthored)
        XCTAssertEqual(
            Int64((byRaw["thr-agent-null-authored"]?.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000),
            expectedNullAuthored,
            "Explicit null latestUserAuthoredMessageAt must use createdAt, never latestUserMessageAt or lastActivityAt"
        )
        XCTAssertEqual(Int64((byRaw["thr-legacy-no-authored-key"]?.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000), expectedLegacy)
        XCTAssertEqual(
            Int64((byRaw["thr-created-only"]?.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000),
            expectedCreatedOnly,
            "lastPromptAt must NEVER fall back to lastActivityAt or updatedAt"
        )
    }

    // MARK: - Bug C.2: Browse page ordering never truncates running or pinned threads behind old settled rows

    func testBugC2_BrowseSearchThreadsPrioritizesRunningAndPinnedAheadOfSettledRows() async throws {
        let bridge = SpyBridge()
        let envID = "22222222-3333-4444-5555-666666666666"
        let client = makeClient(
            bridge: bridge,
            machines: [makeMachineRecord(envID: envID, nodeID: "node-mbp", name: "jun's MacBook Pro")]
        )
        client.lock.withLock {
            client.socketIDByEnv[envID] = "sock-1"
            client.connectionStatusByEnv[envID] = .online
        }

        // Emit 70 settled threads with very recent updatedAt, PLUS 1 running thread & 1 pinned unsettled thread with older updatedAt.
        var cards: [[String: Any]] = []
        for i in 0..<70 {
            let sec = String(format: "%02d", i % 60)
            let min = String(format: "%02d", 10 + (i / 60))
            cards.append([
                "id": "thr-settled-\(i)",
                "kind": "user",
                "title": "Old settled \(i)",
                "status": "idle",
                "settledOverride": "settled",
                "createdAt": "2026-12-01T00:00:00Z",
                "updatedAt": "2026-12-20T12:\(min):\(sec)Z",
                "lastActivityAt": "2026-12-20T12:\(min):\(sec)Z",
                "appliedSeq": i + 1,
                "cardSeq": i + 1,
            ])
        }
        cards.append([
            "id": "thr-running-design",
            "kind": "user",
            "title": "근데 디자인이...",
            "status": "running",
            "activeRunId": "run-live-1",
            "createdAt": "2026-12-20T05:00:00Z",
            "latestUserAuthoredMessageAt": "2026-12-20T06:00:00Z",
            "updatedAt": "2026-12-20T06:00:00Z",
            "appliedSeq": 90,
            "cardSeq": 90,
        ])
        cards.append([
            "id": "thr-pinned-goat2goat",
            "kind": "user",
            "title": "GOAT2GOAT",
            "status": "idle",
            "pinnedAt": "2026-12-18T00:00:00Z",
            "pinOrderKey": "n",
            "createdAt": "2026-12-18T00:00:00Z",
            "latestUserAuthoredMessageAt": "2026-12-19T00:00:00Z",
            "updatedAt": "2026-12-19T00:00:00Z",
            "appliedSeq": 91,
            "cardSeq": 91,
        ])
        cards.append([
            "id": "thr-active-newest",
            "kind": "user",
            "title": "Fresh unsettled active",
            "status": "idle",
            "createdAt": "2026-12-20T04:00:00Z",
            "latestUserAuthoredMessageAt": "2026-12-20T07:00:00Z",
            "updatedAt": "2026-12-20T07:00:00Z",
            "appliedSeq": 92,
            "cardSeq": 92,
        ])

        let frameJSON = LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards])
        client.frames.handleInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: frameJSON, machineNameLookup: { _ in "MBP" })

        let page = try await client.searchThreads(query: ThreadSearchQuery(query: "", limit: 60))
        let rawIDs = page.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(page.items.count, 60)
        XCTAssertEqual(rawIDs[0], "thr-running-design", "Running thread must sit at the front of browse page 1")
        XCTAssertEqual(rawIDs[1], "thr-pinned-goat2goat", "Pinned unsettled thread must precede active and settled rows on page 1")
        XCTAssertEqual(rawIDs[2], "thr-active-newest", "Unsettled active thread must precede old settled rows on page 1")

        // C-Gate P0-1 & P1-3 regression: 70 unread finished local subagents + a side chat + a locally-read
        // expired-snooze thread MUST NEVER evict Pinned/Active rows or jump ahead of them on browse page 1!
        var noisyCards: [[String: Any]] = []
        for i in 0..<70 {
            noisyCards.append([
                "id": "thr-sub-unread-\(i)",
                "kind": "user",
                "title": "Unread finished subagent \(i)",
                "status": "idle",
                "unread": true,
                "parent": ["threadId": "thr-settled-0"],
                "createdAt": "2026-12-20T11:00:00Z",
                "updatedAt": "2026-12-20T12:59:00Z",
                "appliedSeq": 200 + i,
                "cardSeq": 200 + i,
            ])
        }
        noisyCards.append([
            "id": "thr-sidechat-unread",
            "kind": "user",
            "title": "Hidden side chat",
            "status": "idle",
            "unread": true,
            "sideChatOf": "thr-settled-0",
            "createdAt": "2026-12-20T11:30:00Z",
            "updatedAt": "2026-12-20T12:59:30Z",
            "appliedSeq": 300,
            "cardSeq": 300,
        ])
        noisyCards.append([
            "id": "thr-read-expired-snooze",
            "kind": "user",
            "title": "Already read snooze",
            "status": "idle",
            "snoozedUntil": "2026-12-20T01:00:00Z",
            "createdAt": "2026-12-10T00:00:00Z",
            "updatedAt": "2026-12-20T01:00:00Z",
            "appliedSeq": 301,
            "cardSeq": 301,
        ])
        let noisyJSON = LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": noisyCards])
        client.frames.handleInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: noisyJSON, machineNameLookup: { _ in "MBP" })
        // Mark the expired-snooze thread locally read so localVisitedMs >= snoozedUntil.
        let readMs = Int64(Date().timeIntervalSince1970 * 1000.0)
        client.frames.markCardLocallyRead(scopedID: "\(envID)::thr-read-expired-snooze", visitedAtMs: readMs)

        let pageAfterNoise = try await client.searchThreads(query: ThreadSearchQuery(query: "", limit: 60))
        let noisyRawIDs = pageAfterNoise.items.map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(noisyRawIDs[0], "thr-running-design")
        XCTAssertEqual(noisyRawIDs[1], "thr-pinned-goat2goat", "Unread subagents and read expired snoozes must NEVER evict Pinned rows")
        XCTAssertEqual(noisyRawIDs[2], "thr-active-newest", "Unread subagents must NEVER evict Active rows")
        XCTAssertFalse(noisyRawIDs.prefix(3).contains("thr-read-expired-snooze"), "Locally read expired-snooze thread must not jump ahead of Pinned/Active")
    }

    // MARK: - Bug C.3: Settled/woke parents & unread local subagents must NOT flood Priority

    func testBugC3_SettledWokeAndUnreadLocalSubagentsDoNotFloodPriority() throws {
        let frames = LiveGoatCoreClientFrames()
        let envID = "env-prio"
        let payload = """
        {
          "type": "cards_changed",
          "cards": [
            {
              "id": "thr-main-settled",
              "kind": "user",
              "title": "고트2 메인스레드",
              "status": "idle",
              "settledOverride": "settled",
              "wokeAt": "2026-12-20T04:00:00Z",
              "createdAt": "2026-12-01T00:00:00Z",
              "updatedAt": "2026-12-20T04:00:00Z",
              "children": { "running": 0, "total": 139, "needsYou": 0, "done": 139, "failed": 0 },
              "appliedSeq": 100,
              "cardSeq": 1
            },
            {
              "id": "thr-main-sub-1",
              "kind": "user",
              "title": "Old local subagent",
              "status": "idle",
              "unread": true,
              "parent": { "threadId": "thr-main-settled" },
              "createdAt": "2026-12-05T00:00:00Z",
              "updatedAt": "2026-12-05T01:00:00Z",
              "appliedSeq": 10,
              "cardSeq": 2
            },
            {
              "id": "thr-grok-idle",
              "kind": "user",
              "title": "Grok Bot 조작 테스트",
              "status": "idle",
              "createdAt": "2026-12-10T00:00:00Z",
              "updatedAt": "2026-12-10T01:00:00Z",
              "children": { "running": 0, "total": 176, "needsYou": 0, "done": 176, "failed": 0 },
              "appliedSeq": 200,
              "cardSeq": 3
            },
            {
              "id": "thr-grok-sub-1",
              "kind": "user",
              "title": "Grok unread subagent",
              "status": "idle",
              "unread": true,
              "parent": { "threadId": "thr-grok-idle" },
              "createdAt": "2026-12-10T00:30:00Z",
              "updatedAt": "2026-12-10T00:40:00Z",
              "appliedSeq": 11,
              "cardSeq": 4
            },
            {
              "id": "thr-active-with-approval-sub",
              "kind": "user",
              "title": "Parent with live approval subagent",
              "status": "idle",
              "createdAt": "2026-12-20T08:00:00Z",
              "updatedAt": "2026-12-20T08:00:00Z",
              "children": { "running": 0, "total": 1, "needsYou": 1, "done": 0, "failed": 0 },
              "appliedSeq": 20,
              "cardSeq": 5
            },
            {
              "id": "thr-sub-approval",
              "kind": "user",
              "title": "Approval subagent",
              "status": "needs_you",
              "needsYou": { "kind": "approval" },
              "openAsks": 1,
              "parent": { "threadId": "thr-active-with-approval-sub" },
              "createdAt": "2026-12-20T08:01:00Z",
              "updatedAt": "2026-12-20T08:01:00Z",
              "appliedSeq": 21,
              "cardSeq": 6
            }
          ]
        }
        """
        frames.handleInboundFrame(environmentID: envID, socketID: "s1", rawJSON: payload, machineNameLookup: { _ in "MBP" })

        let now = Date(timeIntervalSince1970: Double(RFC3339FastParser.parseEpochMs("2026-12-20T09:00:00Z")!) / 1000.0)
        let threads = frames.liveThreads()
        let batch = frames.threadList.buildLifecycleSnapshotBatch(
            threadIDs: threads.map(\.id),
            envIDs: [envID],
            connectedEnvs: [envID],
            fallbackActiveEnv: envID,
            queuedScopedKeys: [],
            now: now
        )
        let snap = ThreadListLifecycleSnapshot(
            lifecycles: batch.lifecycles,
            capabilities: [envID: [.settlement, .snooze, .pinning]]
        )

        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = snap
        input.now = now
        let layout = ThreadListPartition.build(input)

        let priorityRaw = layout.priorityThreadIDs.map { HostScopedThreadID.rawThreadID(from: $0) }
        XCTAssertFalse(
            priorityRaw.contains("thr-main-settled"),
            "Settled parent with historical wokeAt or unread local subagents must NEVER flood Priority"
        )
        XCTAssertFalse(
            priorityRaw.contains("thr-grok-idle"),
            "Idle parent with unread finished local subagents must NEVER flood Priority"
        )
        XCTAssertEqual(
            priorityRaw,
            ["thr-active-with-approval-sub"],
            "Only the parent whose card counts a local subagent waiting for approval should lift into Priority"
        )
        XCTAssertEqual(layout.settledCount, 1, "고트2 메인스레드 must land in the collapsed Settled shelf")
    }

    // MARK: - Bug C.4: Launch-group child dots use filled circles with RN colors (no hollow outline rings)

    func testBugC4_LaunchGroupDotsUseFilledCirclesMatchingRNColors() throws {
        // RN `thread-list-v2-group-rows.tsx:16-20`:
        // working: bg-foreground-muted (nil hex -> palette.foregroundMuted)
        // attention: bg-adaptive-blue-600-400 (0x2563EB light / 0x60A5FA dark)
        // finished: bg-adaptive-emerald-600-400 (0x059669 light / 0x34D399 dark)
        XCTAssertEqual(launchStateDotHex(.attention, dark: false), GoatHexColor(hex: 0x2563EB))
        XCTAssertEqual(launchStateDotHex(.attention, dark: true), GoatHexColor(hex: 0x60A5FA))
        XCTAssertEqual(launchStateDotHex(.finished, dark: false), GoatHexColor(hex: 0x059669))
        XCTAssertEqual(launchStateDotHex(.finished, dark: true), GoatHexColor(hex: 0x34D399))
        XCTAssertNil(launchStateDotHex(.working, dark: false))
        XCTAssertNil(launchStateDotHex(.working, dark: true))

        // Verify `LaunchStateDot` renders filled `Circle().fill(...)` (no hollow `strokeBorder`).
        let sourceURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Agents/SubagentTreeAndLaunchFoldView.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        let dotStart = try XCTUnwrap(source.range(of: "struct LaunchStateDot: View"))
        let dotEnd = try XCTUnwrap(source.range(of: "public struct ThreadLaunchGroupRowView"))
        let dotBody = String(source[dotStart.lowerBound..<dotEnd.lowerBound])
        XCTAssertFalse(dotBody.contains("strokeBorder"), "LaunchStateDot must render filled dots, never hollow outline rings")
        XCTAssertTrue(dotBody.contains("Circle()") && dotBody.contains(".fill("))
    }

    // MARK: - Bug C.5: Terminal roster cold-start cooldown & running/pinned/recent scan coverage

    func testBugC5_TerminalRosterDoesNotArmCooldownWhenEmptyAndScansRunningAndPinnedThreads() async throws {
        let bridge = SpyBridge()
        let envID = "33333333-4444-5555-6666-777777777777"
        let client = makeClient(
            bridge: bridge,
            machines: [makeMachineRecord(envID: envID, nodeID: "node-mbp", name: "jun's MacBook Pro")],
            activeID: envID
        )
        client.lock.withLock {
            client.socketIDByEnv[envID] = "sock-1"
            client.connectionStatusByEnv[envID] = .online
        }

        bridge.setRpcHandler { method, paramsJSON in
            guard method == "terminal_list",
                  let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
                  let tid = obj["threadId"] as? String else {
                return (true, "{}", nil)
            }
            if tid == "thr-pin-5" || tid == "thr-run-6" || tid == "thr-recent-7" || tid == "thr-recent-8" {
                let termID = "term-\(tid)"
                return (true, #"{"terminals":[{"terminalId":"\#(termID)","title":"zsh","cwd":"/repo","status":"running"}]}"#, nil)
            }
            return (true, #"{"terminals":[]}"#, nil)
        }

        // 1. Cold start before any cards arrive: returns 0 sessions, does NOT arm the 15s cooldown,
        // and schedules a single terminal refresh on the first `cards_caught_up` with live threads.
        final class NotifyCounter: @unchecked Sendable {
            private let lock = NSLock()
            private var n = 0
            func inc() { lock.withLock { n += 1 } }
            var value: Int { lock.withLock { n } }
        }
        let notifyCounter = NotifyCounter()
        let observer = NotificationCenter.default.addObserver(forName: .goatLiveTerminalsDidChange, object: nil, queue: nil) { _ in
            notifyCounter.inc()
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        let coldSnap = try await client.loadTerminalSnapshot(threadID: nil)
        XCTAssertTrue(coldSnap.sessions.isEmpty)

        // 2. Cards arrive right after (within < 1s): 4 idle newer threads + pinned + running + recent threads holding 4 terminals.
        let cards: [[String: Any]] = [
            ["id": "thr-idle-1", "kind": "user", "title": "Idle 1", "status": "idle", "updatedAt": "2026-12-20T12:00:00Z", "appliedSeq": 1, "cardSeq": 1],
            ["id": "thr-idle-2", "kind": "user", "title": "Idle 2", "status": "idle", "updatedAt": "2026-12-20T11:59:00Z", "appliedSeq": 2, "cardSeq": 2],
            ["id": "thr-idle-3", "kind": "user", "title": "Idle 3", "status": "idle", "updatedAt": "2026-12-20T11:58:00Z", "appliedSeq": 3, "cardSeq": 3],
            ["id": "thr-idle-4", "kind": "user", "title": "Idle 4", "status": "idle", "updatedAt": "2026-12-20T11:57:00Z", "appliedSeq": 4, "cardSeq": 4],
            ["id": "thr-pin-5", "kind": "user", "title": "Pinned", "status": "idle", "pinnedAt": "2026-12-19T00:00:00Z", "updatedAt": "2026-12-20T10:00:00Z", "appliedSeq": 5, "cardSeq": 5],
            ["id": "thr-run-6", "kind": "user", "title": "Running", "status": "running", "activeRunId": "r1", "updatedAt": "2026-12-20T09:00:00Z", "appliedSeq": 6, "cardSeq": 6],
            ["id": "thr-recent-7", "kind": "user", "title": "Recent 7", "status": "idle", "updatedAt": "2026-12-20T11:56:00Z", "appliedSeq": 7, "cardSeq": 7],
            ["id": "thr-recent-8", "kind": "user", "title": "Recent 8", "status": "idle", "updatedAt": "2026-12-20T11:55:00Z", "appliedSeq": 8, "cardSeq": 8],
        ]
        client.frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "cards": cards]),
            machineNameLookup: { _ in "MBP" }
        )
        client.frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"cards_caught_up","subId":"s1"}"#,
            machineNameLookup: { _ in "MBP" }
        )
        // Second cards_caught_up must not re-fire after the one-shot catch-up trigger was consumed.
        client.frames.handleInboundFrame(
            environmentID: envID,
            socketID: "sock-1",
            rawJSON: #"{"type":"cards_caught_up","subId":"s1"}"#,
            machineNameLookup: { _ in "MBP" }
        )
        XCTAssertEqual(notifyCounter.value, 1, "First cards_caught_up after an empty cold/warm scan must trigger exactly one terminal refresh")

        // 3. Immediate second loadTerminalSnapshot must scan (not blocked by empty cold-start cooldown) and find all 4 terminals!
        let warmSnap = try await client.loadTerminalSnapshot(threadID: nil)
        XCTAssertEqual(
            warmSnap.sessions.count,
            4,
            "Post-cold-start terminal roster scan must not be blocked by empty cooldown and must discover all 4 terminals"
        )
    }
}
