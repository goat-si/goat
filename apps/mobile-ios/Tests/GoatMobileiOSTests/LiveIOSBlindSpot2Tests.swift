import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Comprehensive regression suite for iOS-BlindSpot-2:
/// 1. P0-15: APNs cloud relay entitlement + auth update re-sync + paired deviceId + HostFrame::PhoneAlert & TemporaryWebSessionAlert
/// 2. P1-12: HistorySearch isOwnedAgent, fractional ISO-8601, "waiting" -> .waiting, find_in_thread (with machine)
/// 3. P1-20 & P2-08: Bot notification deep-link routing + ComposerDictationEngine speechAvailable check
/// 4. IOS-P0-11 & IOS-P0-1: Background live mic teardown + ScheduledTasks storm, bounded concurrency & editor lockout/recovery
final class LiveIOSBlindSpot2Tests: XCTestCase {
    // MARK: - Test Doubles

    private final class RecordingPushBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct PushCall: Equatable {
            let baseUrl: String
            let accountId: String
            let deviceId: String
            let platform: String
            let pushToken: String
            let environment: String
            let entitlement: String
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var calls: [PushCall] = []
        private var openedByEnv: [(environmentID: String, socketID: String)] = []
        private var rpcLog: [(method: String, clientRequestID: String?)] = []
        var failPredicate: (@Sendable (PushCall) -> Bool)?

        var pushCalls: [PushCall] { lock.withLock { calls } }
        var openedSocketPairs: [(environmentID: String, socketID: String)] { lock.withLock { openedByEnv } }
        var recordedRpcCalls: [(method: String, clientRequestID: String?)] { lock.withLock { rpcLog } }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            lock.withLock { openedByEnv.append((environmentID: environmentID, socketID: request.socketID)) }
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            lock.withLock { rpcLog.append((method: method, clientRequestID: clientRequestID)) }
            return try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func penHttpRequest(request: PenHttpRequest) async throws -> PenHttpUploadResponse { try await inner.penHttpRequest(request: request) }

        func registerPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            platform: String,
            pushToken: String,
            environment: String,
            entitlement: String,
            timeoutMs: UInt64
        ) throws {
            let call = PushCall(
                baseUrl: baseUrl,
                accountId: accountId,
                deviceId: deviceId,
                platform: platform,
                pushToken: pushToken,
                environment: environment,
                entitlement: entitlement
            )
            lock.withLock { calls.append(call) }
            if failPredicate?(call) == true {
                throw GoatCoreError.rpcFailure(message: "simulated transient failure")
            }
        }
    }

    private final class SendableBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: T
        init(_ initial: T) { storage = initial }
        func withValue<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&storage) } }
        var value: T { lock.withLock { storage } }
    }

    private actor SpyVoiceRecorder: VoiceAudioRecording {
        var isRecording = false
        var cancelCount = 0
        var startCount = 0

        func prepareToRecord() async throws {}

        func startRecording(maxDurationSeconds: Int) async throws {
            isRecording = true
            startCount += 1
        }

        func startRecording(sessionID: UUID, maxDurationSeconds: Int) async throws {
            _ = sessionID
            _ = maxDurationSeconds
            isRecording = true
            startCount += 1
        }

        func stopRecording() async throws -> URL? {
            isRecording = false
            return nil
        }

        func cancelRecording() async {
            isRecording = false
            cancelCount += 1
        }

        func sampleDecibels() async -> Double? {
            isRecording ? -20.0 : nil
        }
    }

    private struct GrantedPermission: VoicePermissionAuthorizing {
        func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
    }

    private struct FakeTranscriber: VoiceAudioTranscribing {
        let location: VoiceTranscriptionLocation = .thisDevice
        let locale: String = "en-US"
        func prepare() async throws {}
        func transcribe(audioURL: URL) async throws -> String { "transcribed" }
    }

    private static func makeConnectedLiveClient(
        bridge: RecordingPushBridge,
        machines: [(envID: String, nodeID: String, displayName: String)] = [("env-hub", "nodehub1234567890123456789", "Studio Hub")],
        connect: Bool = true
    ) async throws -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend())
        store.savePairedMachines(machines.map { item in
            PersistedPairedMachineRecord(
                environmentID: item.envID,
                nodeID: item.nodeID,
                displayName: item.displayName,
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                relays: ["wss://relay.example.com"],
                direct: [],
                hostAddress: "wss://relay.example.com",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )
        })
        if let first = machines.first {
            store.saveActiveMachineID(first.envID)
        }
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        if connect {
            _ = try await client.loadWorkspaceSnapshot()
            // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
            for item in machines.dropFirst() { _ = try await client.reconnectMachine(id: item.envID) }
            for opened in bridge.openedSocketPairs {
                bridge.inner.triggerWake(with: NativeChangeBatch(
                    changes: [.socketStateChanged(environmentID: opened.environmentID, socketID: opened.socketID, state: "connected", detail: nil)],
                    hasMore: false
                ))
            }
            await client.waitForDrainIdle()
        }
        return client
    }

    private static func parseJSON(_ raw: String?) -> [String: Any]? {
        guard let raw, let data = raw.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }

    // MARK: - 1. P0-15: Cloud Relay Entitlement, Paired deviceId, Auth Update Re-Sync & Phone/TempWeb Alerts

    func testApnsRegistrationSuppliesCloudEntitlementUsesPairedPhoneIDAndResyncsOnAuthUpdate() async throws {
        let bridge = RecordingPushBridge()
        let client = try await Self.makeConnectedLiveClient(bridge: bridge)
        let socketID = try XCTUnwrap(bridge.openedSocketPairs.first?.socketID)

        // Isolate from host macOS Keychain by injecting an in-memory cloud session keychain reader.
        let cloudBackend = InMemoryKeychainBackend()
        client.presenceAndPush.setCloudEntitlementReader { accountID in
            LivePresenceAndPushState.readEntitlementFromCloudKeychain(
                accountID: accountID,
                accessGroup: nil,
                backend: cloudBackend
            )
        }

        // Real Rust HostFrame::PhoneHello omits push.entitlement and carries authoritative phoneId.
        bridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {
          "type": "phone_hello",
          "environmentId": "env-hub",
          "phoneId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
          "label": "Studio Hub",
          "push": {
            "baseUrl": "https://push.trygoat.ai",
            "accountId": "acct-real-1"
          }
        }
        """)
        client.registerApnsDeviceTokenHex("aabbccdd11223344", environment: "production")
        await client.waitForPushRegistrationIdle()

        // Without a real cloud entitlement, must fail closed instead of sending an empty Bearer token (HTTP 401).
        XCTAssertTrue(
            bridge.pushCalls.isEmpty,
            "Must not call registerPushDevice with empty entitlement (causes HTTP 401)"
        )

        // Persist cloud session with real relay entitlement into cloud Keychain and broadcast auth update.
        let cloudStorage = MobileCloudKeychainStorage(group: nil, backend: cloudBackend)
        try cloudStorage.setSecret(
            key: "signed-mobile-session",
            value: #"{"accountId":"acct-real-1","entitlement":"ent-cloud-token-v1"}"#
        )
        NotificationCenter.default.post(name: .goatCloudAuthSessionDidUpdate, object: nil)
        await client.waitForPushRegistrationIdle()

        XCTAssertEqual(bridge.pushCalls.count, 1)
        let firstCall = try XCTUnwrap(bridge.pushCalls.first)
        XCTAssertEqual(firstCall.entitlement, "ent-cloud-token-v1")
        XCTAssertEqual(firstCall.deviceId, "aaaaaaaaaaaaaaaaaaaaaaaaaa", "Must use paired phoneId, never random ios-<uuid>")
        XCTAssertFalse(firstCall.deviceId.hasPrefix("ios-"))
        XCTAssertEqual(firstCall.accountId, "acct-real-1")
        XCTAssertEqual(firstCall.platform, "ios")
        XCTAssertEqual(firstCall.environment, "production")

        // Duplicate token with same entitlement deduplicates.
        client.registerApnsDeviceTokenHex("aabbccdd11223344", environment: "production")
        await client.waitForPushRegistrationIdle()
        XCTAssertEqual(bridge.pushCalls.count, 1)

        // Explicit auth entitlement rotation re-syncs with new token.
        client.updateCloudRelayEntitlement("ent-cloud-token-v2", accountID: "acct-real-1")
        await client.waitForPushRegistrationIdle()
        XCTAssertEqual(bridge.pushCalls.count, 2)
        XCTAssertEqual(bridge.pushCalls.last?.entitlement, "ent-cloud-token-v2")
        XCTAssertEqual(bridge.pushCalls.last?.deviceId, "aaaaaaaaaaaaaaaaaaaaaaaaaa")

        // Generic auth update (userInfo: nil) invalidates stale in-memory cache and re-reads fresh Keychain state.
        try cloudStorage.setSecret(
            key: "signed-mobile-session",
            value: #"{"accountId":"acct-real-1","entitlement":"ent-cloud-token-v3"}"#
        )
        NotificationCenter.default.post(name: .goatCloudAuthSessionDidUpdate, object: nil)
        await client.waitForPushRegistrationIdle()
        XCTAssertEqual(bridge.pushCalls.count, 3)
        XCTAssertEqual(bridge.pushCalls.last?.entitlement, "ent-cloud-token-v3")
    }

    /// phone_hello with push_seal/1, a relay registration, the key request and its confirmation, over the live client.
    func testARegisteredPhoneAsksEveryCapableComputerForItsPushKeyAndConfirmsIt() async throws {
        final class MemoryKeys: SealedPushKeyStoring, @unchecked Sendable {
            var stored: [String: SealedPushKey] = [:]
            func all() -> [SealedPushKey]? { Array(stored.values) }
            func key(_ kid: String) -> SealedPushKey? { stored[kid] }
            func save(_ key: SealedPushKey) -> Bool { stored[key.kid] = key; return true }
            func remove(_ kid: String) { stored[kid] = nil }
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("push-seal-\(UUID().uuidString)")
        let suite = "push-seal-\(UUID().uuidString)"
        defer {
            try? FileManager.default.removeItem(at: folder)
            UserDefaults().removePersistentDomain(forName: suite)
        }
        let keys = MemoryKeys(), bridge = RecordingPushBridge()
        let client = try await Self.makeConnectedLiveClient(bridge: bridge)
        client.sealedPush = SealedPushProvisioner(
            storage: SealedPushStorage(keys: keys, ledgers: SealedPushLedgerStore(directory: folder), defaultsSuite: suite),
            defaults: try XCTUnwrap(UserDefaults(suiteName: suite))
        )
        let socketID = try XCTUnwrap(bridge.openedSocketPairs.first?.socketID)
        func asks() -> [[String: Any]] {
            bridge.inner.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }.filter { $0["type"] as? String == "push_seal_key" }
        }
        func hello(_ capabilities: String) {
            bridge.inner.inboundFrameHandler?("env-hub", socketID, """
            {"type":"phone_hello","environmentId":"env-hub","phoneId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","label":"Hub","hello":{"capabilities":[\(capabilities)]},
             "push":{"baseUrl":"https://push.trygoat.ai","accountId":"acct-1","entitlement":"ent-1"}}
            """)
        }
        client.registerApnsDeviceTokenHex("aabbccdd11223344", environment: "production")
        hello("")
        await client.waitForPushRegistrationIdle()
        XCTAssertEqual(bridge.pushCalls.count, 1)
        XCTAssertTrue(asks().isEmpty, "an older host is not asked")

        hello(#""push_seal/1""#)
        await client.waitForPushRegistrationIdle()
        let ask = try XCTUnwrap(asks().first)
        XCTAssertEqual(ask["accountId"] as? String, "acct-1")
        XCTAssertEqual(ask["deviceId"] as? String, bridge.pushCalls.first?.deviceId, "the id the relay knows")
        XCTAssertNil(ask["knownKid"])

        let key = SealedPushKey(accountID: "acct-1", deviceID: ask["deviceId"] as! String, environmentID: "env-hub", pairedAs: "env-hub", epoch: 1, root: Data(repeating: 7, count: 32))
        bridge.inner.inboundFrameHandler?("env-hub", socketID, """
        {"type":"push_seal_key","reqId":"\(ask["reqId"] as! String)","environmentId":"env-hub","accountId":"acct-1","deviceId":"\(key.deviceID)",
         "keyEpoch":1,"kid":"\(key.kid)","pushSealKey":"\(key.root.base64URL)","confirmed":false}
        """)
        await client.waitForDrainIdle()
        XCTAssertEqual(asks().count, 2)
        XCTAssertEqual(asks().last?["knownKid"] as? String, key.kid)
        XCTAssertEqual(keys.stored[key.kid], key)
        client.purgeDataAfterRevocation(environmentID: "env-hub")
        XCTAssertTrue(keys.stored.isEmpty, "the key of a computer that removed this phone is gone")
        XCTAssertTrue(keys.save(key))
        _ = try await client.removeMachine(id: "env-hub")
        XCTAssertTrue(keys.stored.isEmpty, "an unpaired computer's key is gone")
    }

    func testApnsRegistrationFallsThroughPairedMachinesForSameAccountWithoutEnvIDThrash() async throws {
        let bridge = RecordingPushBridge()
        bridge.failPredicate = { call in call.deviceId == "aaaaaaaaaaaaaaaaaaaaaaaaaa" }
        let client = try await Self.makeConnectedLiveClient(
            bridge: bridge,
            machines: [
                ("env-a", "nodeaaaaaaaaaaaaaaaaaaaaaa", "Host A"),
                ("env-b", "nodebbbbbbbbbbbbbbbbbbbbbb", "Host B"),
            ]
        )
        client.presenceAndPush.setCloudEntitlementReader { _ in "ent-multi-1" }

        for opened in bridge.openedSocketPairs {
            let phoneID = opened.environmentID == "env-a" ? "aaaaaaaaaaaaaaaaaaaaaaaaaa" : "bbbbbbbbbbbbbbbbbbbbbbbbbb"
            bridge.inner.inboundFrameHandler?(opened.environmentID, opened.socketID, """
            {
              "type": "phone_hello",
              "environmentId": "\(opened.environmentID)",
              "phoneId": "\(phoneID)",
              "push": {
                "baseUrl": "https://push.trygoat.ai",
                "accountId": "acct-shared"
              }
            }
            """)
        }
        // Let the passes queued by the hellos finish, so exactly one pass sees the token.
        await client.waitForPushRegistrationIdle()
        client.registerApnsDeviceTokenHex("1122334455667788", environment: "sandbox")
        await client.waitForPushRegistrationIdle()

        // Host A fails, so Host B MUST be attempted and succeed for the same account.
        XCTAssertEqual(bridge.pushCalls.map(\.deviceId), ["aaaaaaaaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbbbbbbbb"])
    }

    func testClientPresenceRecordedOfflineIsSentOnConnect() async throws {
        let bridge = RecordingPushBridge()
        let client = try await Self.makeConnectedLiveClient(bridge: bridge, connect: false)
        client.updateClientPresence(ClientPresenceState(focused: false, visible: false, mode: "threads"))
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(bridge.openedSocketPairs.isEmpty, "A hidden app must not dial")

        client.updateClientPresence(ClientPresenceState(focused: false, visible: true, mode: "threads"))
        _ = try await client.loadWorkspaceSnapshot()
        let opened = try XCTUnwrap(bridge.openedSocketPairs.first)
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: opened.environmentID, socketID: opened.socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        func lastPresence() -> [String: Any]? {
            bridge.inner.rawFramesSent
                .compactMap { Self.parseJSON($0.text) }
                .last(where: { ($0["type"] as? String) == "set_client_presence" })
        }
        XCTAssertEqual(lastPresence()?["focused"] as? Bool, false)
        XCTAssertEqual(lastPresence()?["visible"] as? Bool, true)
        XCTAssertEqual(lastPresence()?["mode"] as? String, "threads")

        // Hiding the app while connected tells the host, so it stops holding push alerts back.
        client.updateClientPresence(ClientPresenceState(focused: false, visible: false, mode: "threads"))
        XCTAssertEqual(lastPresence()?["visible"] as? Bool, false)
        XCTAssertEqual(lastPresence()?["focused"] as? Bool, false)
    }

    func testPhoneAlertAndTemporaryWebSessionAlertFramesAreHandledAndDeduplicated() async throws {
        let bridge = RecordingPushBridge()
        let client = try await Self.makeConnectedLiveClient(bridge: bridge)
        let socketID = try XCTUnwrap(bridge.openedSocketPairs.first?.socketID)

        let phoneAlerts = SendableBox<[HostPhoneAlertEvent]>([])
        let tempWebAlerts = SendableBox<[HostTemporaryWebSessionAlertEvent]>([])

        let phoneObs = NotificationCenter.default.addObserver(forName: .goatLivePhoneAlert, object: nil, queue: nil) { note in
            if let event = note.userInfo?["event"] as? HostPhoneAlertEvent {
                phoneAlerts.withValue { $0.append(event) }
            }
        }
        let webObs = NotificationCenter.default.addObserver(forName: .goatLiveTemporaryWebSessionAlert, object: nil, queue: nil) { note in
            if let alert = note.userInfo?["alert"] as? HostTemporaryWebSessionAlertEvent {
                tempWebAlerts.withValue { $0.append(alert) }
            }
        }
        defer {
            NotificationCenter.default.removeObserver(phoneObs)
            NotificationCenter.default.removeObserver(webObs)
        }

        let phoneAlertFrame = """
        {
          "type": "phone_alert",
          "eventId": "evt-001",
          "kind": "bot_reply",
          "threadId": "thr-bot-42",
          "botId": "ops-bot",
          "preview": "Deploy succeeded",
          "viaPush": false
        }
        """
        bridge.inner.inboundFrameHandler?("env-hub", socketID, phoneAlertFrame)
        bridge.inner.inboundFrameHandler?("env-hub", socketID, phoneAlertFrame) // duplicate eventId ignored

        let capturedPhone = phoneAlerts.value
        XCTAssertEqual(capturedPhone.count, 1)
        XCTAssertEqual(capturedPhone.first?.eventID, "evt-001")
        XCTAssertEqual(capturedPhone.first?.kind, .botReply)
        XCTAssertEqual(capturedPhone.first?.botID, "ops-bot")
        XCTAssertEqual(capturedPhone.first?.preview, "Deploy succeeded")
        XCTAssertEqual(capturedPhone.first?.viaPush, false)
        XCTAssertEqual(
            capturedPhone.first?.deepLink,
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-hub", threadId: "env-hub::thr-bot-42")))),
            "the thread is the chat the reply is in"
        )

        let tempWebFrame = """
        {
          "type": "temporary_web_session_alert",
          "alert": {
            "sessionId": "websess_1234567890",
            "origin": "https://web.trygoat.ai",
            "browserLabel": "Safari on macOS",
            "ipRegion": "Seoul, KR",
            "createdAt": "2026-12-20T12:00:00Z",
            "expiresAt": "2026-12-20T13:00:00Z"
          }
        }
        """
        bridge.inner.inboundFrameHandler?("env-hub", socketID, tempWebFrame)
        bridge.inner.inboundFrameHandler?("env-hub", socketID, tempWebFrame) // duplicate sessionId ignored

        let capturedWeb = tempWebAlerts.value
        XCTAssertEqual(capturedWeb.count, 1)
        XCTAssertEqual(capturedWeb.first?.sessionID, "websess_1234567890")
        XCTAssertEqual(capturedWeb.first?.origin, "https://web.trygoat.ai")
        XCTAssertEqual(capturedWeb.first?.browserLabel, "Safari on macOS")
        XCTAssertEqual(capturedWeb.first?.ipRegion, "Seoul, KR")
        _ = client
    }

    // MARK: - 2. P1-12: HistorySearch isOwnedAgent, Fractional ISO-8601, "waiting" -> .waiting, find_in_thread

    func testHistorySearchPreservesUserThreadsFractionalDatesAndWaitingStatus() async throws {
        let bridge = RecordingPushBridge()
        bridge.inner.rpcResponder = { method, _ in
            guard method == "search_threads" else { return (true, "{}", nil) }
            return (true, """
            {
              "searchThreads": {
                "matches": [
                  {
                    "threadId": "thr-user-1",
                    "host": "env-hub",
                    "hostName": "Studio Hub",
                    "title": "Human chat",
                    "snippet": "needle in human thread",
                    "kind": "user",
                    "status": "waiting",
                    "updatedAt": "2026-12-20T12:34:56.789Z",
                    "archived": false
                  },
                  {
                    "threadId": "thr-bot-1",
                    "host": "env-hub",
                    "hostName": "Studio Hub",
                    "title": "Bot chat",
                    "snippet": "needle in bot thread",
                    "kind": "bot",
                    "status": "working",
                    "updatedAt": "2026-12-20T12:10:00Z",
                    "archived": false
                  },
                  {
                    "threadId": "thr-worker-1",
                    "host": "env-hub",
                    "hostName": "Studio Hub",
                    "title": "Worker subagent",
                    "snippet": "needle in worker",
                    "kind": "worker",
                    "status": "running",
                    "updatedAt": "2026-12-20T12:00:00Z",
                    "archived": false
                  }
                ],
                "total": 3,
                "hasMore": false
              }
            }
            """, nil)
        }
        let client = try await Self.makeConnectedLiveClient(bridge: bridge)
        let result = try await client.searchThreads(query: ThreadSearchQuery(
            query: "needle",
            ownedAgentsOnly: true
        ))

        XCTAssertEqual(result.items.map(\.title), ["Human chat", "Bot chat"], "Human 'user' and 'bot' threads must be kept while 'worker' is excluded")
        let userThread = try XCTUnwrap(result.items.first)
        XCTAssertTrue(userThread.isOwnedAgent)
        XCTAssertEqual(userThread.status, .waiting, "'waiting' status must map to .waiting, not .approval")
        XCTAssertNotNil(userThread.updatedAt, "Fractional ISO-8601 timestamp must parse")
    }

    func testFindInThreadWiresLocalAndRemoteMachineAndRemoteHistorySearch() async throws {
        let bridge = RecordingPushBridge()
        let recordedRPCs = SendableBox<[(method: String, params: [String: Any])]>([])
        bridge.inner.rpcResponder = { method, paramsJSON in
            guard method == "find_in_thread" else { return (true, "{}", nil) }
            if let obj = Self.parseJSON(paramsJSON) {
                recordedRPCs.withValue { $0.append((method: method, params: obj)) }
            }
            return (true, """
            {
              "threadFindMatches": {
                "threadId": "thr-99",
                "machine": { "nodeId": "node-remote-1", "name": "Remote Box" },
                "matches": [
                  { "entryId": "msg-10", "runId": "run-2", "occurrence": 0, "seq": 44 },
                  { "entryId": "msg-10", "runId": "run-2", "occurrence": 1, "seq": 44 },
                  { "entryId": "msg-12", "occurrence": 0, "seq": 51, "sourceThreadId": "thr-parent" }
                ],
                "total": 3,
                "truncated": false,
                "incomplete": false,
                "scannedThroughSeq": 55
              }
            }
            """, nil)
        }

        let client = try await Self.makeConnectedLiveClient(bridge: bridge)

        // 1. Local find_in_thread omits `machine` and does not attach clientRequestId
        let localRes = try await client.findInThread(
            environmentID: "env-hub",
            threadID: "env-hub::thr-local",
            query: "deploy",
            includeInherited: true
        )
        XCTAssertEqual(localRes.matches.count, 3)
        XCTAssertEqual(localRes.total, 3)
        XCTAssertEqual(localRes.scannedThroughSeq, 55)
        XCTAssertEqual(localRes.matches.last?.sourceThreadId, "thr-parent")

        let firstCall = try XCTUnwrap(recordedRPCs.value.first)
        XCTAssertEqual(firstCall.method, "find_in_thread")
        XCTAssertEqual(firstCall.params["threadId"] as? String, "thr-local")
        XCTAssertEqual(firstCall.params["query"] as? String, "deploy")
        XCTAssertEqual(firstCall.params["includeInherited"] as? Bool, true)
        XCTAssertNil(firstCall.params["machine"])
        let findRPCs = bridge.recordedRpcCalls.filter { $0.method == "find_in_thread" }
        XCTAssertEqual(findRPCs.count, 1)
        XCTAssertNil(findRPCs.first?.clientRequestID, "FindInThread is a reqId-only frame and must omit clientRequestId")

        // 2. Remote `goat2-remote:` thread attaches `machine` and strips composite prefix from `threadId`
        let remoteRes = try await client.findInThread(
            environmentID: "env-hub",
            threadID: "goat2-remote:node-remote-1:thr-99",
            query: "deploy"
        )
        XCTAssertEqual(remoteRes.machineNodeId, "node-remote-1")
        let secondCall = try XCTUnwrap(recordedRPCs.value.dropFirst().first)
        XCTAssertEqual(secondCall.method, "find_in_thread")
        XCTAssertEqual(secondCall.params["threadId"] as? String, "thr-99")
        let machineWire = secondCall.params["machine"] as? [String: Any]
        XCTAssertEqual(machineWire?["nodeId"] as? String, "node-remote-1")

        // 3. `searchThreadHistory` with `.thread` scope on a remote thread uses `find_in_thread` instead of returning empty
        let historyRes = try await client.searchThreadHistory(
            environmentID: "env-hub",
            threadID: "goat2-remote:node-remote-1:thr-99",
            query: "deploy",
            scope: .thread
        )
        XCTAssertEqual(historyRes.hits.count, 2, "Deduplicates multiple occurrences in same entryId into distinct hits")
        XCTAssertEqual(historyRes.hits.first?.threadId, "goat2-remote:node-remote-1:thr-99")
        XCTAssertEqual(historyRes.hits.first?.messageId, "msg-10")
        XCTAssertEqual(recordedRPCs.value.count, 3)
    }

    // MARK: - 3. P1-20 & P2-08: Bot DeepLink & Dictation speechAvailable

    func testBotDeepLinkRoutesDirectlyToGoatBotDetail() {
        let fromPath = GoatDeepLink.parse(path: "bot/env-studio/ops-bot")
        XCTAssertEqual(fromPath, .detail(.goatBot(botId: "ops-bot", rosterEnvironmentId: "env-studio")))

        let fromURL = GoatDeepLink.parse(URL(string: "goat2://bot/env-studio/ops-bot")!)
        XCTAssertEqual(fromURL, .detail(.goatBot(botId: "ops-bot", rosterEnvironmentId: "env-studio")))

        let fromBotOnly = GoatDeepLink.parse(URL(string: "goat2://bot/ops-bot")!)
        XCTAssertEqual(fromBotOnly, .detail(.goatBot(botId: "ops-bot", rosterEnvironmentId: nil)))

        let fromBareBot = GoatDeepLink.parse(URL(string: "goat2://bot")!)
        XCTAssertEqual(fromBareBot, .detail(.goatBot(botId: nil, rosterEnvironmentId: nil)))

        let fromNotif = GoatDeepLink.fromNotificationUserInfo([
            "environmentId": "env-studio",
            "botId": "ops-bot",
            "kind": "bot_reply",
        ])
        XCTAssertEqual(fromNotif, .detail(.goatBot(botId: "ops-bot", rosterEnvironmentId: "env-studio")))

        let fromBotReplyWithThread = GoatDeepLink.fromNotificationUserInfo([
            "environmentId": "env-studio",
            "botId": "ops-bot",
            "threadId": "thr-bot-9",
            "kind": "bot_reply",
        ])
        XCTAssertEqual(
            fromBotReplyWithThread,
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::thr-bot-9"))))
        )
    }

    @MainActor
    func testDictationResolveTranscriberSkipsExplicitHostWithoutSpeechAvailable() async throws {
        let bridge = RecordingPushBridge()
        let client = try await Self.makeConnectedLiveClient(
            bridge: bridge,
            machines: [
                ("env-no-speech", "nodeaaaaaaaaaaaaaaaaaaaaaa", "No Speech Host"),
                ("env-with-speech", "nodebbbbbbbbbbbbbbbbbbbbbb", "Speech Host"),
            ]
        )
        for opened in bridge.openedSocketPairs {
            let caps = opened.environmentID == "env-with-speech" ? #"["speech"]"# : "[]"
            bridge.inner.inboundFrameHandler?(opened.environmentID, opened.socketID, """
            {
              "type": "phone_hello",
              "environmentId": "\(opened.environmentID)",
              "capabilities": \(caps),
              "scopes": ["orchestration:operate"]
            }
            """)
        }

        let storage = MemoryPreferenceStorage()
        let prefs = SettingsPreferences(storage: storage)
        prefs.update { $0.voiceTranscriptionEnvironmentId = "env-no-speech" }

        let resolved = ComposerDictationEngine.resolveTranscriber(
            client: client,
            preferences: prefs,
            locale: Locale(identifier: "en-US"),
            onDeviceFactory: { _ in nil }
        )
        XCTAssertEqual(
            resolved?.location,
            .remote(label: "Speech Host"),
            "Must skip explicit target when speechAvailable == false instead of recording and failing 503"
        )

        // When explicit target DOES advertise speech, it is selected.
        prefs.update { $0.voiceTranscriptionEnvironmentId = "env-with-speech" }
        let explicitSpeech = ComposerDictationEngine.resolveTranscriber(
            client: client,
            preferences: prefs,
            locale: Locale(identifier: "en-US"),
            onDeviceFactory: { _ in nil }
        )
        XCTAssertEqual(explicitSpeech?.location, .remote(label: "Speech Host"))
    }

    // MARK: - 4. IOS-P0-11: Immediate Audio Recorder Teardown on willResignActive / didEnterBackground

    @MainActor
    func testBackgroundGuardedVoiceRecorderStopsMicImmediatelyOnWillResignActiveAndDidEnterBackground() async {
        let center = NotificationCenter()
        let spy = SpyVoiceRecorder()
        let voice = ComposerDictationEngine.makeVoiceInput(
            recorder: spy,
            permissionAuthorizer: GrantedPermission(),
            notificationCenter: center,
            onDeviceFactory: { _ in FakeTranscriber() }
        )

        await voice.start()
        XCTAssertEqual(voice.state.phase, .recording)
        let startedRecording = await spy.isRecording
        XCTAssertTrue(startedRecording)

        // App resigns active -> recorder MUST immediately stop & tear down mic.
        center.post(name: ComposerDictationEngine.appWillResignActiveNotification, object: nil)
        // Each stop cancels twice: once from the recorder guard and once from the view model.
        await waitUntilPolled("both cancels of the first stop") { await spy.cancelCount == 2 }
        let deadline1 = ContinuousClock.now.advanced(by: .seconds(2))
        while voice.state.phase == .recording && ContinuousClock.now < deadline1 {
            await Task.yield()
        }
        let recordingAfterResign = await spy.isRecording
        let cancelsAfterResign = await spy.cancelCount
        XCTAssertFalse(recordingAfterResign, "Mic recorder must never stay open after willResignActive")
        XCTAssertGreaterThanOrEqual(cancelsAfterResign, 1)
        XCTAssertEqual(voice.state.phase, .error)

        // Starting while still backgrounded must fail closed without leaving recorder open.
        await voice.start()
        let recordingWhileBackgrounded = await spy.isRecording
        XCTAssertFalse(recordingWhileBackgrounded)
        XCTAssertEqual(voice.state.phase, .error)

        // Returning to foreground restores recording, then didEnterBackground tears it down again.
        center.post(name: ComposerDictationEngine.appDidBecomeActiveNotification, object: nil)
        await voice.start()
        XCTAssertEqual(voice.state.phase, .recording)
        let restarted = await spy.isRecording
        XCTAssertTrue(restarted)

        let cancelsBeforeBackground = await spy.cancelCount
        center.post(name: ComposerDictationEngine.appDidEnterBackgroundNotification, object: nil)
        XCTAssertEqual(cancelsBeforeBackground, 4, "The start refused in the background cancels twice as well")
        await waitUntilPolled("both cancels of the second stop") { await spy.cancelCount == 6 }
        let deadline2 = ContinuousClock.now.advanced(by: .seconds(2))
        while voice.state.phase == .recording && ContinuousClock.now < deadline2 {
            await Task.yield()
        }
        let recordingAfterBackground = await spy.isRecording
        XCTAssertFalse(recordingAfterBackground, "Mic recorder must never stay open after didEnterBackground")
        XCTAssertEqual(voice.state.phase, .error)

        // Idle background transitions must not spuriously invoke cancelRecording / deactivate AVAudioSession.
        let idleCancelBaseline = await spy.cancelCount
        center.post(name: ComposerDictationEngine.appDidBecomeActiveNotification, object: nil)
        center.post(name: ComposerDictationEngine.appWillResignActiveNotification, object: nil)
        center.post(name: ComposerDictationEngine.appDidEnterBackgroundNotification, object: nil)
        await Task.yield()
        let idleCancelAfter = await spy.cancelCount
        XCTAssertEqual(idleCancelAfter, idleCancelBaseline, "Idle background transitions should not spuriously cancel recorder")
    }

    // MARK: - 5. IOS-P0-1: ScheduledTasks Storm Elimination, Bounded Concurrency & Editor Lockout/Recovery

    @MainActor
    func testScheduledTasksListEliminatesStormOnUnchangedChurnAndBoundsConcurrency() async {
        let count = 12
        let targets = (0..<count).map { SettingsScheduledTasksTarget(id: "env-\($0)", label: "Host \($0)") }
        let machines = targets.map { SettingsMachineRecord(id: $0.id, label: $0.label, status: .online) }
        let task = GoatScheduledTask(
            id: "t1",
            projectID: "p1",
            title: "Daily",
            prompt: "Check",
            enabled: true,
            schedule: .interval(everyMilliseconds: 300_000)
        )
        @MainActor final class ListCounter {
            var totalLoads = 0
            var activeLoads = 0
            var peakConcurrentLoads = 0
            var gates: [CheckedContinuation<Void, Never>] = []
            var holdFirstWave = true
        }
        let counter = ListCounter()
        let model = SettingsScheduledTasksModel(
            targets: targets,
            hasAvailableTargets: true,
            load: { _ in
                counter.totalLoads += 1
                counter.activeLoads += 1
                counter.peakConcurrentLoads = max(counter.peakConcurrentLoads, counter.activeLoads)
                if counter.holdFirstWave {
                    await withCheckedContinuation { continuation in
                        counter.gates.append(continuation)
                    }
                }
                counter.activeLoads -= 1
                return GoatScheduledTasksResult(
                    tasks: [task],
                    projects: [GoatScheduledTaskProject(id: "p1", title: "GOAT")],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            readRoutineCrud: { _ in true },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        model.connectionDebounceNanoseconds = 0

        // Initial load through syncConnectionStates bounds concurrency to <= 4.
        let initialSync = Task { await model.syncConnectionStates(machines) }
        let waveDeadline = ContinuousClock.now.advanced(by: .seconds(2))
        while counter.gates.count < SettingsScheduledTasksModel.maxConcurrentRefreshes && ContinuousClock.now < waveDeadline {
            await Task.yield()
        }
        XCTAssertEqual(counter.activeLoads, SettingsScheduledTasksModel.maxConcurrentRefreshes)
        XCTAssertEqual(counter.peakConcurrentLoads, SettingsScheduledTasksModel.maxConcurrentRefreshes)
        counter.holdFirstWave = false
        let queuedGates = counter.gates
        counter.gates.removeAll()
        for gate in queuedGates { gate.resume() }
        await initialSync.value

        XCTAssertEqual(counter.totalLoads, count)
        XCTAssertLessThanOrEqual(counter.peakConcurrentLoads, SettingsScheduledTasksModel.maxConcurrentRefreshes)
        XCTAssertTrue(targets.allSatisfy { model.canManage($0) })

        // 20 rapid workspace churn ticks with unchanged machines must fire ZERO RPCs and keep canManage true.
        for _ in 0..<20 {
            model.connectionChanged(machines)
        }
        await model.waitForPendingConnectionRefreshesForTesting()
        XCTAssertEqual(counter.totalLoads, count, "Unchanged workspace churn must fire 0 redundant RPCs")
        XCTAssertTrue(targets.allSatisfy { model.canManage($0) })

        // Disconnecting only env-0 drops ONLY env-0 fail-closed without touching env-1..env-11.
        var partialOffline = machines
        partialOffline[0].status = .offline
        model.connectionChanged(partialOffline)
        await model.waitForPendingConnectionRefreshesForTesting()
        XCTAssertFalse(model.canManage(targets[0]))
        XCTAssertTrue(targets.dropFirst().allSatisfy { model.canManage($0) })
        XCTAssertEqual(counter.totalLoads, count, "Disconnecting env-0 must not re-fetch healthy env-1..env-11")
    }

    @MainActor
    func testScheduledTaskEditorDoesNotLockOutOnUnchangedChurnAndRecoversFromTransientError() async {
        let project = GoatScheduledTaskProject(id: "p1", title: "GOAT 2")
        let task = GoatScheduledTask(
            id: "t1",
            projectID: "p1",
            title: "Daily",
            prompt: "Check",
            enabled: true,
            schedule: .interval(everyMilliseconds: 300_000)
        )
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: [project], timeZone: "UTC")
        @MainActor final class EditorHostState {
            var loadCalls = 0
            var shouldFailLoad = false
        }
        let hostState = EditorHostState()
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: task,
                projects: [project],
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in task },
            updateTask: { _, _ in task },
            rotateWebhookSecret: { _, _ in fatalError() },
            loadTasks: { _ in
                hostState.loadCalls += 1
                if hostState.shouldFailLoad {
                    throw GoatCoreError.rpcFailure(message: "transient timeout")
                }
                return GoatScheduledTasksResult(
                    tasks: [task],
                    projects: [project],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            readRoutineCrud: { _ in true }
        )
        model.connectionDebounceNanoseconds = 0
        model.transientErrorRetryCooldownSeconds = 0

        let online = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]
        await model.syncConnectionStates(online)
        XCTAssertFalse(model.isEnvironmentDisconnected)
        XCTAssertTrue(model.canSubmit)
        let baselineCalls = hostState.loadCalls

        // 15 rapid 80ms workspace notifications with unchanged online machine must NOT lock out or storm RPCs.
        for _ in 0..<15 {
            model.connectionChanged(online)
        }
        await model.waitForPendingConnectionRefreshForTesting()
        XCTAssertFalse(model.isEnvironmentDisconnected, "Unchanged online workspace ticks must NEVER flip isEnvironmentDisconnected to true")
        XCTAssertTrue(model.canSubmit, "Unchanged online workspace ticks must NEVER lock out editor save")
        XCTAssertEqual(hostState.loadCalls, baselineCalls, "Unchanged online workspace ticks must not storm RPCs")

        // Transient RPC error while machine remains online must fail closed WITHOUT setting permanent disconnect lockout.
        hostState.shouldFailLoad = true
        await model.refreshAccess()
        XCTAssertFalse(model.isEnvironmentDisconnected, "Transient RPC error must not permanently mark online host disconnected")
        XCTAssertFalse(model.canSubmit)

        // Subsequent retry recovers cleanly.
        hostState.shouldFailLoad = false
        await model.retryAccessRefresh()
        XCTAssertFalse(model.isEnvironmentDisconnected)
        XCTAssertTrue(model.canManage)
        XCTAssertTrue(model.canSubmit)

        // Real disconnect fails closed immediately, and reconnect recovers cleanly.
        let offline = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .offline)]
        model.connectionChanged(offline)
        XCTAssertTrue(model.isEnvironmentDisconnected)
        XCTAssertFalse(model.canSubmit)

        model.connectionChanged(online)
        await model.waitForPendingConnectionRefreshForTesting()
        XCTAssertFalse(model.isEnvironmentDisconnected)
        XCTAssertTrue(model.canSubmit)
    }

    @MainActor
    func testScheduledTasksListDoesNotStarveDebounceOnInitialLoadOrFailureRecoveryUnderChurn() async {
        let target = SettingsScheduledTasksTarget(id: "studio", label: "Mac Studio")
        let online = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]
        let task = GoatScheduledTask(
            id: "t1",
            projectID: "p1",
            title: "Daily",
            prompt: "Check",
            enabled: true,
            schedule: .interval(everyMilliseconds: 300_000)
        )
        @MainActor final class StarvationProbe {
            var debounceStarts = 0
            var debounceCancels = 0
            var loadCalls = 0
            var shouldFail = false
            var debounceGate: CheckedContinuation<Void, any Error>?
        }
        let probe = StarvationProbe()
        let model = SettingsScheduledTasksModel(
            targets: [target],
            hasAvailableTargets: true,
            load: { _ in
                probe.loadCalls += 1
                if probe.shouldFail {
                    throw GoatCoreError.rpcFailure(message: "transient")
                }
                return GoatScheduledTasksResult(
                    tasks: [task],
                    projects: [GoatScheduledTaskProject(id: "p1", title: "GOAT")],
                    timeZone: "UTC",
                    canToggle: true,
                    canRunNow: true,
                    mobileRoutineCrud: true,
                    canWrite: true
                )
            },
            readRoutineCrud: { _ in true },
            setEnabled: { _, _, _ in },
            runNow: { _, _ in }
        )
        model.connectionDebounceNanoseconds = 250_000_000
        model.transientFailureRetryCooldownSeconds = 0
        model.debounceWait = { _ in
            probe.debounceStarts += 1
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    probe.debounceGate = continuation
                }
            } onCancel: {
                Task { @MainActor in
                    probe.debounceCancels += 1
                    probe.debounceGate?.resume(throwing: CancellationError())
                    probe.debounceGate = nil
                }
            }
        }

        // 1. Initial load: fire 15 rapid ticks while debounce timer is armed -> must NOT cancel/starve.
        model.connectionChanged(online)
        let deadline1 = ContinuousClock.now.advanced(by: .seconds(2))
        while probe.debounceGate == nil && ContinuousClock.now < deadline1 { await Task.yield() }
        for _ in 0..<15 {
            model.connectionChanged(online)
        }
        XCTAssertEqual(probe.debounceStarts, 1, "Initial load debounce must not be restarted by unchanged churn ticks")
        XCTAssertEqual(probe.debounceCancels, 0)
        probe.shouldFail = true
        probe.debounceGate?.resume(returning: ())
        probe.debounceGate = nil
        await model.waitForPendingConnectionRefreshesForTesting()
        XCTAssertEqual(probe.loadCalls, 1)
        if case .failed = model.states[target.id] {
            // Expected transient failure
        } else {
            XCTFail("Expected transient .failed state")
        }

        // 2. Transient failure recovery: fire 15 rapid ticks while recovery debounce is armed -> must NOT starve.
        probe.shouldFail = false
        model.connectionChanged(online)
        let deadline2 = ContinuousClock.now.advanced(by: .seconds(2))
        while probe.debounceGate == nil && ContinuousClock.now < deadline2 { await Task.yield() }
        for _ in 0..<15 {
            model.connectionChanged(online)
        }
        XCTAssertEqual(probe.debounceStarts, 2)
        XCTAssertEqual(probe.debounceCancels, 0, "Recovery debounce must not be cancelled by unchanged churn ticks")
        probe.debounceGate?.resume(returning: ())
        probe.debounceGate = nil
        await model.waitForPendingConnectionRefreshesForTesting()
        XCTAssertEqual(probe.loadCalls, 2)
        XCTAssertTrue(model.canManage(target))
    }

    @MainActor
    func testScheduledTaskEditorReconnectDoesNotStarveOrCancelInFlightRPCUnderChurn() async {
        let project = GoatScheduledTaskProject(id: "p1", title: "GOAT 2")
        let task = GoatScheduledTask(
            id: "t1",
            projectID: "p1",
            title: "Daily",
            prompt: "Check",
            enabled: true,
            schedule: .interval(everyMilliseconds: 300_000)
        )
        let env = SettingsScheduledTaskEditorEnvironment(id: "studio", label: "Mac Studio", projects: [project], timeZone: "UTC")
        @MainActor final class ReconnectProbe {
            var debounceStarts = 0
            var debounceCancels = 0
            var loadCalls = 0
            var loadCancels = 0
            var debounceGate: CheckedContinuation<Void, any Error>?
            var loadGate: CheckedContinuation<GoatScheduledTasksResult, any Error>?
        }
        let probe = ReconnectProbe()
        let result = GoatScheduledTasksResult(
            tasks: [task],
            projects: [project],
            timeZone: "UTC",
            canToggle: true,
            canRunNow: true,
            mobileRoutineCrud: true,
            canWrite: true
        )
        let model = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: task,
                projects: [project],
                timeZone: "UTC",
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in task },
            updateTask: { _, _ in task },
            rotateWebhookSecret: { _, _ in fatalError() },
            loadTasks: { _ in
                probe.loadCalls += 1
                return try await withTaskCancellationHandler {
                    try await withCheckedThrowingContinuation { continuation in
                        probe.loadGate = continuation
                    }
                } onCancel: {
                    Task { @MainActor in
                        probe.loadCancels += 1
                        probe.loadGate?.resume(throwing: CancellationError())
                        probe.loadGate = nil
                    }
                }
            },
            readRoutineCrud: { _ in true }
        )
        model.connectionDebounceNanoseconds = 250_000_000
        model.debounceWait = { _ in
            probe.debounceStarts += 1
            try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    probe.debounceGate = continuation
                }
            } onCancel: {
                Task { @MainActor in
                    probe.debounceCancels += 1
                    probe.debounceGate?.resume(throwing: CancellationError())
                    probe.debounceGate = nil
                }
            }
        }

        let offline = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .offline)]
        let online = [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)]

        // Disconnect first, then reconnect under continuous 80 ms workspace churn.
        model.connectionChanged(offline)
        XCTAssertTrue(model.isEnvironmentDisconnected)
        XCTAssertFalse(model.canSubmit)

        // Phase A: churn ticks during the 250 ms reconnect debounce window must NOT cancel/starve it.
        model.connectionChanged(online)
        let deadline1 = ContinuousClock.now.advanced(by: .seconds(2))
        while probe.debounceGate == nil && ContinuousClock.now < deadline1 { await Task.yield() }
        for _ in 0..<15 {
            model.connectionChanged(online)
        }
        XCTAssertEqual(probe.debounceStarts, 1)
        XCTAssertEqual(probe.debounceCancels, 0, "Reconnect debounce must not starve under unchanged online churn")

        // Release debounce -> reconnect RPC starts and suspends while isEnvironmentDisconnected is still true.
        probe.debounceGate?.resume(returning: ())
        probe.debounceGate = nil
        let deadline2 = ContinuousClock.now.advanced(by: .seconds(2))
        while probe.loadGate == nil && ContinuousClock.now < deadline2 { await Task.yield() }
        XCTAssertTrue(model.isEnvironmentDisconnected, "Still awaiting host reconnect RPC")

        // Phase B: churn ticks while reconnect RPC is in flight must NOT cancel the in-flight RPC!
        for _ in 0..<15 {
            model.connectionChanged(online)
        }
        XCTAssertEqual(probe.loadCalls, 1)
        XCTAssertEqual(probe.loadCancels, 0, "In-flight reconnect RPC must not be cancelled by unchanged online churn")
        XCTAssertEqual(probe.debounceStarts, 1)

        // Complete reconnect RPC -> editor recovers cleanly in 1 RPC.
        probe.loadGate?.resume(returning: result)
        probe.loadGate = nil
        await model.waitForPendingConnectionRefreshForTesting()
        XCTAssertFalse(model.isEnvironmentDisconnected)
        XCTAssertTrue(model.canManage)
        XCTAssertTrue(model.canSubmit)
        XCTAssertEqual(probe.loadCalls, 1)
    }
}
