import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Focused red-first regression suite for Build 11 CorePerf fixes:
/// - P0-1: 20-host `.goatLiveWorkspaceDidChange` coalescing across all 13+ frame types & outbox cancellation/empty-cache
/// - P0-2: Non-blocking off-MainActor hot-shell & shellSummary helpers
/// - P1-1: Eliminate connect-time `LocalUiOnly` `list_bots {}` spam while preserving valid Pen bot paths
/// - P1-2: `LiveSubscriptionHub.ensureHookInstalled` active at startup (`fleet_delta` dedup + `artifact_updated` epochs)
/// - P1-4: `ensureThreadSubscribed` transient `subscribeTopic` failure recovery
/// - P1-5: Outbox attachment preservation on drain & post-restart `retryOutboxMessage`
/// - P1-6: `NSNull` handling in `LiveGoatCoreClientFrames+CardParsing.swift`
final class Build11CorePerfFixesTests: XCTestCase {

    // MARK: - Instrumented Bridge Wrapper

    private final class CorePerfSpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _listOutboxCalls = 0
        private var _shellSummaryCalls = 0
        private var _shellSummaryOnMainThreadCalls = 0
        private var _subscribeTopicAttempts: [(envID: String, topic: String, paramsJSON: String?)] = []
        private var _subscribeTopicFailuresRemaining = 0
        private var _onListOutbox: (@Sendable (String) -> Void)?

        var listOutboxCalls: Int { lock.withLock { _listOutboxCalls } }
        var shellSummaryCalls: Int { lock.withLock { _shellSummaryCalls } }
        var shellSummaryOnMainThreadCalls: Int { lock.withLock { _shellSummaryOnMainThreadCalls } }
        var subscribeTopicAttempts: [(envID: String, topic: String, paramsJSON: String?)] {
            lock.withLock { _subscribeTopicAttempts }
        }

        func setSubscribeTopicFailures(_ count: Int) {
            lock.withLock { _subscribeTopicFailuresRemaining = count }
        }

        func setOnListOutbox(_ handler: (@Sendable (String) -> Void)?) {
            lock.withLock { _onListOutbox = handler }
        }

        func resetCounts() {
            lock.withLock {
                _listOutboxCalls = 0
                _shellSummaryCalls = 0
                _shellSummaryOnMainThreadCalls = 0
                _subscribeTopicAttempts.removeAll()
            }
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
            let shouldFail: Bool = lock.withLock {
                _subscribeTopicAttempts.append((environmentID, topic, paramsJSON))
                if topic == "subscribe_thread", _subscribeTopicFailuresRemaining > 0 {
                    _subscribeTopicFailuresRemaining -= 1
                    return true
                }
                return false
            }
            if shouldFail {
                throw GoatCoreError.rpcFailure(message: "transient subscribe_thread transport failure")
            }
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
            let hook = lock.withLock { () -> (@Sendable (String) -> Void)? in
                _listOutboxCalls += 1
                return _onListOutbox
            }
            hook?(environmentID)
            return try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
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
        func shellSummary() -> NativeShellSummaryRecord? {
            let onMain = Thread.isMainThread
            lock.withLock {
                _shellSummaryCalls += 1
                if onMain { _shellSummaryOnMainThreadCalls += 1 }
            }
            return inner.shellSummary()
        }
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

    private final class AtomicCounter: @unchecked Sendable {
        private let lock = NSLock()
        private var _value = 0
        func increment() { lock.withLock { _value += 1 } }
        var value: Int { lock.withLock { _value } }
    }

    private func makeFleet(
        machineCount: Int,
        hotShellStore: NativeHotShellSnapshotStore? = nil
    ) -> (client: LiveGoatCoreClient, spy: CorePerfSpyBridge, envIDs: [String]) {
        let spy = CorePerfSpyBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        var records: [PersistedPairedMachineRecord] = []
        var envIDs: [String] = []
        for idx in 1...machineCount {
            let envID = "env-b11-\(idx)"
            envIDs.append(envID)
            records.append(PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: "node-b11-\(idx)",
                displayName: "Mac \(idx)",
                remoteNoisePubB64: Data(repeating: UInt8(idx & 0x7F), count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.\(idx)",
                routeKindRaw: "pen_relay"
            ))
        }
        store.savePairedMachines(records)
        let client = LiveGoatCoreClient(
            bridge: spy,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: hotShellStore ?? NativeHotShellSnapshotStore.inMemory()
        )
        return (client, spy, envIDs)
    }

    private func attachOnlineSockets(_ envIDs: [String], on client: LiveGoatCoreClient) {
        client.lock.withLock {
            for (idx, envID) in envIDs.enumerated() {
                client.socketIDByEnv[envID] = "sock-b11-\(idx + 1)"
                client.connectionStatusByEnv[envID] = .online
            }
        }
    }

    // MARK: - P0-1: 20-Host Workspace Notification Storm & PendingOutbox Cache/Cancellation

    func testP0_1_AllUncoalescedFrameTypesAcross20HostsCoalesceIntoBoundedBurst() async throws {
        let (client, spy, envIDs) = makeFleet(machineCount: 20)
        attachOnlineSockets(envIDs, on: client)

        let notifCounter = AtomicCounter()
        let obs = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange,
            object: nil,
            queue: nil
        ) { _ in
            notifCounter.increment()
        }
        defer { NotificationCenter.default.removeObserver(obs) }

        // Emit all 13+ frame types across 20 hosts synchronously in a tight burst.
        for (idx, envID) in envIDs.enumerated() {
            let sockID = "sock-b11-\(idx + 1)"
            let frames: [[String: Any]] = [
                ["type": "phone_hello", "environmentId": envID, "label": "Mac \(idx + 1)"],
                ["type": "projects", "projects": [["id": "proj-\(idx)", "title": "Repo \(idx)"]]],
                ["type": "providers", "providers": []],
                ["type": "fleet", "machines": []],
                ["type": "fleet_summary", "subId": "sub-f-\(idx)", "machines": []],
                ["type": "fleet_delta", "subId": "sub-f-\(idx)", "updated": [["machine": ["nodeId": "peer-\(idx)", "label": "Peer \(idx)"]]]],
                ["type": "bot_changed", "bot": ["botId": "bot-\(idx)", "name": "Bot \(idx)", "role": "main"]],
                ["type": "bot_upsert", "bot": ["botId": "bot-u-\(idx)", "name": "Upsert \(idx)"]],
                ["type": "bot_delete", "botId": "bot-u-\(idx)"],
                ["type": "bot_profiles", "bots": [["botId": "bot-p-\(idx)", "name": "Profile \(idx)"]]],
                ["type": "host_status", "status": "ok"],
                ["type": "settings", "settings": ["goatBotAlerts": "all"]],
                ["type": "inbox", "items": []],
                ["type": "cards_caught_up", "subId": "sub-c-\(idx)"],
            ]
            for frame in frames {
                spy.inner.emitInboundFrame(
                    environmentID: envID,
                    socketID: sockID,
                    rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame)
                )
            }
        }

        // Synchronous storm must NOT have posted hundreds of notifications immediately.
        let immediateCount = notifCounter.value
        XCTAssertLessThanOrEqual(
            immediateCount,
            2,
            "20 hosts × 14 frame types must coalesce instead of firing synchronous storm (got \(immediateCount))"
        )

        // Await the 60ms coalescing timer deterministically without fixed sleeps.
        if notifCounter.value == 0 {
            let flushExpectation = XCTNSNotificationExpectation(name: .goatLiveWorkspaceDidChange)
            await fulfillment(of: [flushExpectation], timeout: 2.0)
        }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            client.workspaceNotifyQueue.async { cont.resume() }
        }
        XCTAssertGreaterThanOrEqual(notifCounter.value, 1, "Coalescer must flush at least 1 workspace notification")
        XCTAssertLessThanOrEqual(notifCounter.value, 4, "Coalescer must keep 280 frames within <=4 notifications (got \(notifCounter.value))")
    }

    func testP0_1_PendingNewThreadCreationsShortCircuitsEmptyCacheAndChecksCancellation() async throws {
        let (client, spy, envIDs) = makeFleet(machineCount: 20)
        spy.resetCounts()

        // First query populates empty-cache across 20 environments.
        let first = try await client.pendingNewThreadCreations()
        XCTAssertTrue(first.isEmpty)
        XCTAssertEqual(spy.listOutboxCalls, 20)

        // Second query must hit empty-cache short-circuit (0 SQLite calls).
        spy.resetCounts()
        let second = try await client.pendingNewThreadCreations()
        XCTAssertTrue(second.isEmpty)
        XCTAssertEqual(spy.listOutboxCalls, 0, "Confirmed-empty outbox environments must short-circuit pendingNewThreadCreations()")

        // Invalidating a single environment re-queries strictly 1 environment.
        client.invalidateOutboxEmptyCache(for: envIDs[0])
        spy.resetCounts()
        _ = try await client.pendingNewThreadCreations()
        XCTAssertEqual(spy.listOutboxCalls, 1)

        // Pre-cancelled task must bail immediately with CancellationError and 0 SQLite calls.
        client.invalidateOutboxEmptyCache(for: nil)
        spy.resetCounts()
        let cancelledTask = Task { () throws -> [NewTaskPendingCreation] in
            withUnsafeCurrentTask { $0?.cancel() }
            return try await client.pendingNewThreadCreations()
        }
        do {
            _ = try await cancelledTask.value
            XCTFail("Cancelled pendingNewThreadCreations() must throw CancellationError")
        } catch is CancellationError {
            XCTAssertEqual(spy.listOutboxCalls, 0, "Cancelled task must not query SQLite outbox across 20 hosts")
        }
    }

    // MARK: - P0-2: Non-Blocking Off-MainActor Hot-Shell & ShellSummary

    @MainActor
    func testP0_2_CachedHotShellWorkspaceSnapshotNeverBlocksMainActorOnShellSummaryFFI() async throws {
        let hotShell = NativeHotShellSnapshotStore.inMemory()
        hotShell.writeSync(NativeHotShellSnapshot(
            schemaVersion: NativeHotShellSnapshot.schemaVersion,
            savedAtMs: 1_700_000_000_000,
            activeMachineID: "env-b11-1",
            machines: [
                NativeHotShellMachineSummary(
                    id: "env-b11-1", name: "Mac 1", routeKind: "pen_relay",
                    hostAddress: "100.64.0.1", waiting: 2, running: 1
                ),
            ],
            cards: [
                NativeHotShellCardSummary(
                    id: "env-b11-1::thr-1", environmentID: "env-b11-1", threadID: "thr-1",
                    projectID: "p1", projectName: "goat", machineName: "Mac 1",
                    title: "Cached thread", status: "working", isPinned: false,
                    isOwnedAgent: true, unreadCount: 0, updatedAtMs: 1_700_000_000_000, preview: nil
                ),
            ],
            bots: [],
            inboxCounts: NativeHotShellInboxCounts(needsYou: 2, unread: 0)
        ))
        let (client, spy, _) = makeFleet(machineCount: 21, hotShellStore: hotShell)
        spy.inner.failingConnectEnvironments = ["env-b11-1"]
        spy.inner.shellSummaryResult = NativeShellSummaryRecord(machines: [
            NativeShellMachineCountRecord(machineID: "env-b11-1", totalCards: 5, archivedCards: 0, runningCards: 1, needsYouCards: 2),
        ])
        spy.resetCounts()

        // Frame 0 MainActor call MUST NOT execute synchronous SQLite FFI `shellSummary()` on MainActor.
        let cachedSnap = client.cachedHotShellWorkspaceSnapshot()
        XCTAssertNotNil(cachedSnap)
        XCTAssertEqual(cachedSnap?.machines.first?.waitingCount, 2)
        XCTAssertEqual(spy.shellSummaryOnMainThreadCalls, 0, "cachedHotShellWorkspaceSnapshot() must never call bridge.shellSummary() on MainActor")
        XCTAssertEqual(spy.shellSummaryCalls, 0, "cachedHotShellWorkspaceSnapshot() must rely on hot-shell / in-memory cache without SQLite FFI")

        // Async helpers called from MainActor MUST execute `bridge.shellSummary()` off-MainActor.
        let asyncSnap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(asyncSnap.machines.first?.waitingCount, 2)
        XCTAssertEqual(spy.shellSummaryCalls, 1, "loadWorkspaceSnapshot() must fetch offline shellSummary once")
        XCTAssertEqual(spy.shellSummaryOnMainThreadCalls, 0, "loadWorkspaceSnapshot() must execute bridge.shellSummary() off-MainActor")

        // Disk-backed `NativeHotShellSnapshotStore.readAsync()` & `cachedHotShellWorkspaceSnapshotAsync()` must hydrate cleanly.
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b11-hotshell-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let fileURL = tempDir.appendingPathComponent("hot-shell-v1.json")
        let writerStore = NativeHotShellSnapshotStore(fileURL: fileURL)
        if let seed = hotShell.readCached() { writerStore.writeSync(seed) }
        let coldDiskStore = NativeHotShellSnapshotStore(fileURL: fileURL)
        XCTAssertNil(coldDiskStore.readCached(), "Cold disk store starts with nil memory cache")
        let loaded = await coldDiskStore.readAsync()
        XCTAssertEqual(loaded?.cards.count, 1)
        XCTAssertNotNil(coldDiskStore.readCached(), "readAsync() warms in-memory cache")
        let coldSnap = await coldDiskStore.loadColdWorkspaceSnapshotAsync()
        XCTAssertEqual(coldSnap?.threads.count, 1)
    }

    // MARK: - P1-1: Connect-Time LocalUiOnly `list_bots {}` Spam Eliminated

    func testP1_1_RemotePenConnectNeverSendsLocalUiOnlyListBotsAndHydratesValidPaths() async throws {
        let (client, spy, envIDs) = makeFleet(machineCount: 5)
        spy.inner.rpcResponder = { method, params in
            if method == "list_bots", params.contains("\"machine\"") {
                return (true, #"{"bots":[{"botId":"hub-bot","name":"Hub Bot","role":"main","purpose":"Pool Hub"}]}"#, nil)
            }
            if method == "list_bots" {
                return (false, nil, "local_ui_only")
            }
            return (true, "{}", nil)
        }

        // Connect 5 hosts through real socketStateChanged + phone_hello promotion path.
        for (idx, envID) in envIDs.enumerated() {
            let sockID = "sock-connect-\(idx + 1)"
            spy.inner.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: envID, socketID: sockID, state: "connected", detail: nil)],
                hasMore: false
            ))
            await client.waitForDrainIdle()
            spy.inner.emitInboundFrame(
                environmentID: envID,
                socketID: sockID,
                rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "phone_hello", "environmentId": envID, "label": "Mac \(idx + 1)"])
            )
        }
        await client.waitForDrainIdle()
        await Task.yield()

        // ZERO local `list_bots {}` RPCs without `machine` may ever be sent.
        let localListBots = spy.inner.recordedRPCs.filter { rpc in
            rpc.method == "list_bots" && !rpc.paramsJSON.contains("\"machine\"")
        }
        XCTAssertEqual(
            localListBots.count,
            0,
            "Remote Pen connect must NEVER send LocalUiOnly `list_bots {}` (got \(localListBots.count))"
        )

        // Valid local path: `subscribe_cards` streams `bot_changed` + `cards_caught_up`.
        spy.inner.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-connect-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "bot_changed",
                "bot": ["botId": "local-bot-1", "name": "Local Bot", "role": "main", "purpose": "Local host"],
            ])
        )
        spy.inner.emitInboundFrame(
            environmentID: envIDs[0],
            socketID: "sock-connect-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "cards_caught_up", "subId": "sub-1"])
        )

        // Valid remote Pool Hub path: `host_status` advertises remote `poolOwner` + `poolMain`, hydrated via `list_bots { machine }`.
        spy.inner.emitInboundFrame(
            environmentID: envIDs[1],
            socketID: "sock-connect-2",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status",
                "poolOwner": [
                    "v": 1,
                    "phase": "ready",
                    "nodeId": "hub-remote-1",
                    "generation": 1,
                    "rosterRevision": 1,
                ],
                "poolMain": [
                    "nodeId": "hub-remote-1",
                    "botId": "hub-bot",
                ],
            ])
        )

        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(snap.bots.contains(where: { $0.id == "local-bot-1" }), "Local subscribe_cards bot must hydrate without list_bots {}")
        XCTAssertTrue(snap.bots.contains(where: { $0.id == "hub-bot" }), "Remote Pool Hub bot must hydrate via list_bots { machine }")
        let localListBotsAfter = spy.inner.recordedRPCs.filter { rpc in
            rpc.method == "list_bots" && !rpc.paramsJSON.contains("\"machine\"")
        }
        XCTAssertEqual(localListBotsAfter.count, 0)
    }

    // MARK: - P1-2: `LiveSubscriptionHub.ensureHookInstalled` Active From Startup

    func testP1_2_StartupInstallsLiveSubscriptionHubForFleetDeltaDedupAndArtifactEpochs() async throws {
        let (client, spy, envIDs) = makeFleet(machineCount: 1)
        let envID = envIDs[0]
        attachOnlineSockets(envIDs, on: client)
        client.lock.withLock { client.workspaceBurstCoalesceNanoseconds = 0 }

        // Without ever calling `subscribePullRequest` / `subscribeUsage`, emit `artifact_updated`.
        XCTAssertEqual(LiveSubscriptionHub.shared.artifactEpoch(for: client, environmentID: envID), 0)
        spy.inner.emitInboundFrame(
            environmentID: envID,
            socketID: "sock-b11-1",
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "artifact_updated",
                "artifactId": "art-1",
            ])
        )
        XCTAssertEqual(
            LiveSubscriptionHub.shared.artifactEpoch(for: client, environmentID: envID),
            1,
            "LiveSubscriptionHub hook must be installed at init so artifact_updated bumps epoch from startup"
        )

        // Emit `fleet_summary` followed by 5 identical `fleet_delta` heartbeat frames.
        let summaryFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet_summary",
            "subId": "sub-fleet-1",
            "machines": [
                ["machine": ["nodeId": "peer-1", "label": "Peer 1"], "online": true, "enabled": true, "lastSeenAt": "2026-12-20T10:00:00Z"],
            ],
        ])
        spy.inner.emitInboundFrame(environmentID: envID, socketID: "sock-b11-1", rawJSON: summaryFrame)
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            client.workspaceNotifyQueue.async { cont.resume() }
        }

        let notifCounter = AtomicCounter()
        let obs = NotificationCenter.default.addObserver(forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil) { _ in
            notifCounter.increment()
        }
        defer { NotificationCenter.default.removeObserver(obs) }

        for i in 1...5 {
            let duplicateDelta = LiveGoatCoreClientProjections.encodeJSON([
                "type": "fleet_delta",
                "subId": "sub-fleet-1",
                "updated": [
                    ["machine": ["nodeId": "peer-1", "label": "Peer 1"], "online": true, "enabled": true, "lastSeenAt": "2026-12-20T10:00:0\(i)Z"],
                ],
            ])
            spy.inner.emitInboundFrame(environmentID: envID, socketID: "sock-b11-1", rawJSON: duplicateDelta)
        }
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            client.workspaceNotifyQueue.async { cont.resume() }
        }
        XCTAssertEqual(
            notifCounter.value,
            0,
            "RustFleetProjectorBridge must suppress identical fleet_delta heartbeat frames right from startup (got \(notifCounter.value))"
        )
    }

    // MARK: - P1-4: `ensureThreadSubscribed` Transient Failure Recovery

    func testP1_4_EnsureThreadSubscribedRetriesAfterTransientSubscribeTopicFailure() {
        let (client, spy, envIDs) = makeFleet(machineCount: 1)
        let envID = envIDs[0]
        attachOnlineSockets(envIDs, on: client)
        spy.resetCounts()
        spy.setSubscribeTopicFailures(1)

        // Attempt 1 fails transiently -> must clear pending state instead of permanently blacklisting.
        client.ensureThreadSubscribed(environmentID: envID, rawThreadID: "thr-transient")
        XCTAssertEqual(spy.subscribeTopicAttempts.filter { $0.topic == "subscribe_thread" }.count, 1)

        // Attempt 2 must retry and succeed.
        client.ensureThreadSubscribed(environmentID: envID, rawThreadID: "thr-transient")
        XCTAssertEqual(
            spy.subscribeTopicAttempts.filter { $0.topic == "subscribe_thread" }.count,
            2,
            "Transient subscribeTopic failure must not permanently blacklist the thread from retrying"
        )

        // Attempt 3 after success must deduplicate.
        client.ensureThreadSubscribed(environmentID: envID, rawThreadID: "thr-transient")
        XCTAssertEqual(
            spy.subscribeTopicAttempts.filter { $0.topic == "subscribe_thread" }.count,
            2,
            "Already-subscribed thread must deduplicate subsequent ensureThreadSubscribed calls"
        )
    }

    // MARK: - P1-5: Outbox Attachment Preservation on Drain & Post-Restart Retry

    func testP1_5_DrainPendingOutboxUploadsLocalAttachmentsAndPostRestartRetryWorks() async throws {
        // Create a temporary real file for local attachment upload during drain.
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b11-outbox-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let fileURL = tempDir.appendingPathComponent("notes.txt")
        try Data("hello attachment".utf8).write(to: fileURL)

        let (client, spy, envIDs) = makeFleet(machineCount: 1)
        let envID = envIDs[0]
        attachOnlineSockets(envIDs, on: client)

        spy.inner.rpcResponder = { method, _ in
            switch method {
            case "create_attachment_upload_url":
                return (true, #"{"attachmentUpload":{"attachmentId":"att-uploaded-1","relativeUrl":"/api/attachments/upload/tok-1"}}"#, nil)
            case "send_input":
                return (true, #"{"inputId":"srv-input-1"}"#, nil)
            default:
                return (true, "{}", nil)
            }
        }
        spy.inner.penHttpUploadHandler = { _ in
            PenHttpUploadResponse(
                status: 200,
                body: #"{"type":"file","id":"att-uploaded-1","name":"notes.txt","mimeType":"text/plain","sizeBytes":16}"#
            )
        }

        // Part A: Persisted queued entry carrying unstaged local attachment metadata (e.g. from offline queueOutboxMessage).
        let queuedPayload = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": "thr-attach",
            "text": "See attached file",
            "mode": "followup",
            "attachments": [[
                "id": "local-1",
                "fileName": "notes.txt",
                "mimeType": "text/plain",
                "sizeLabel": "16 B",
                "localURI": fileURL.absoluteString,
            ]],
        ])
        let failedRestartPayload = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": "thr-restart",
            "text": "Retry after restart",
            "mode": "followup",
            "attachments": [[
                "type": "file",
                "id": "att-wire-2",
                "name": "report.txt",
                "mimeType": "text/plain",
                "sizeBytes": 42,
            ]],
        ])
        spy.inner.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-attach-1",
                clientRequestID: "creq-attach-1",
                environmentID: envID,
                scopeID: "thr-attach",
                kind: .threadMessage,
                payloadJSON: queuedPayload,
                status: "queued",
                createdAtMs: 1_000,
                attachmentPathCount: 1
            ),
            NativeOutboxEntryRecord(
                entryID: "outbox-failed-restart",
                clientRequestID: "creq-restart-1",
                environmentID: envID,
                scopeID: "thr-restart",
                kind: .threadMessage,
                payloadJSON: failedRestartPayload,
                status: "failed",
                lastError: "temporary disconnect",
                createdAtMs: 2_000,
                attachmentPathCount: 1
            ),
        ]

        // Drain queued entry -> must upload local attachment and send wire attachment in `send_input`.
        await client.drainPendingOutbox(environmentID: envID)

        let drainSend = try XCTUnwrap(spy.inner.recordedRPCs.first(where: { $0.method == "send_input" && $0.clientRequestID == "creq-attach-1" }))
        let drainObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(drainSend.paramsJSON))
        let drainAttachments = try XCTUnwrap(drainObj["attachments"] as? [[String: Any]])
        XCTAssertEqual(drainAttachments.count, 1, "drainPendingOutbox must preserve & upload local attachments")
        XCTAssertEqual(drainAttachments.first?["id"] as? String, "att-uploaded-1")
        XCTAssertEqual(drainAttachments.first?["type"] as? String, "file")
        XCTAssertNil(drainAttachments.first?["localURI"], "Wire attachment payload must not leak localURI")
        XCTAssertEqual(spy.inner.recordedPenHttpUploads.count, 1)

        // Part B: Post-restart `retryOutboxMessage` for `outbox-failed-restart` (never queued in this process!).
        let retried = try await client.retryOutboxMessage(entryID: "outbox-failed-restart")
        XCTAssertEqual(retried.body, "Retry after restart")
        let retrySend = try XCTUnwrap(spy.inner.recordedRPCs.first(where: { $0.method == "send_input" && $0.clientRequestID == "creq-restart-1" }))
        let retryObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(retrySend.paramsJSON))
        let retryAttachments = try XCTUnwrap(retryObj["attachments"] as? [[String: Any]])
        XCTAssertEqual(retryAttachments.first?["id"] as? String, "att-wire-2", "Post-restart retry must send send_input with preserved attachments")

        // Part C: Unrecoverable or partial attachments must NEVER silently send text-only or a subset.
        let strippedPayload = LiveGoatCoreClientProjections.encodeJSON([
            "threadId": "thr-missing-att",
            "text": "Should not send without attachment",
            "mode": "followup",
        ])
        LiveGoatCoreClient.recordLocalOutboxAttachmentPaths([fileURL.absoluteString], for: "outbox-missing-att")
        defer { LiveGoatCoreClient.removeLocalOutboxAttachmentPaths(for: "outbox-missing-att") }
        spy.inner.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-missing-att", clientRequestID: "creq-missing-att",
                environmentID: envID, scopeID: "thr-missing-att", kind: .threadMessage,
                payloadJSON: strippedPayload, status: "queued", createdAtMs: 3_000, attachmentPathCount: 2
            ),
            NativeOutboxEntryRecord(
                entryID: "outbox-cold-ondemand", clientRequestID: "creq-cold-ondemand",
                environmentID: envID, scopeID: "thr-cold", kind: .threadMessage,
                payloadJSON: failedRestartPayload, status: "failed", createdAtMs: 4_000, attachmentPathCount: 1
            ),
        ]
        await client.drainPendingOutbox(environmentID: envID)
        XCTAssertNil(
            spy.inner.recordedRPCs.first(where: { $0.clientRequestID == "creq-missing-att" }),
            "drainPendingOutbox must never send a subset when localPaths.count < attachmentPathCount"
        )
        // On-demand cold-restart scope hydration works even on a fresh client before drainPendingOutbox runs.
        let (coldClient, coldSpy, coldEnvs) = makeFleet(machineCount: 1)
        coldSpy.inner.outboxEntries = [
            NativeOutboxEntryRecord(
                entryID: "outbox-cold-ondemand", clientRequestID: "creq-cold-ondemand",
                environmentID: coldEnvs[0], scopeID: "thr-cold", kind: .threadMessage,
                payloadJSON: failedRestartPayload, status: "failed", createdAtMs: 4_000, attachmentPathCount: 1
            ),
        ]
        let hydrated = coldClient.hydrateOutboxScopeFromStoreIfNeeded(entryID: "outbox-cold-ondemand")
        XCTAssertEqual(hydrated?.clientRequestID, "creq-cold-ondemand")
    }

    // MARK: - P1-6: `NSNull` Handling in `+CardParsing.swift` (aligned with RN `threadSort.ts:34-43`)

    func testP1_6_CardParsingFallsThroughNSNullLatestUserAuthoredMessageAt() throws {
        let frames = LiveGoatCoreClientFrames()
        let rawCardJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr-nsnull-1",
            "title": "NSNull Prompt Test",
            "status": "idle",
            "createdAt": "2026-12-20T10:00:00Z",
            "latestUserAuthoredMessageAt": null,
            "latestUserMessageAt": "2026-12-20T12:34:56Z",
            "lastActivityAt": "2026-12-20T13:00:00Z",
            "updatedAt": "2026-12-20T13:00:00Z",
            "appliedSeq": 5
          }
        }
        """
        frames.handleInboundFrame(
            environmentID: "env-1",
            socketID: "sock-1",
            rawJSON: rawCardJSON,
            machineNameLookup: { $0 }
        )
        let card = try XCTUnwrap(frames.liveThreads().first(where: { $0.id == "env-1::thr-nsnull-1" }))
        let expectedCreatedMs = try XCTUnwrap(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T10:00:00Z"))
        let actualPromptMs = Int64(((card.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000.0).rounded())
        XCTAssertEqual(
            actualPromptMs,
            expectedCreatedMs,
            "Explicit JSON null for latestUserAuthoredMessageAt must safely yield createdAt (never latestUserMessageAt or lastActivityAt)"
        )

        // When BOTH latestUserAuthoredMessageAt and latestUserMessageAt are JSON null, use createdAt (never lastActivityAt).
        let bothNullJSON = """
        {
          "type": "card_changed",
          "card": {
            "id": "thr-nsnull-2",
            "title": "NSNull Both Test",
            "status": "idle",
            "createdAt": "2026-12-20T10:00:00Z",
            "latestUserAuthoredMessageAt": null,
            "latestUserMessageAt": null,
            "lastActivityAt": "2026-12-20T13:45:00Z",
            "updatedAt": "2026-12-20T13:45:00Z",
            "appliedSeq": 6
          }
        }
        """
        frames.handleInboundFrame(
            environmentID: "env-1",
            socketID: "sock-1",
            rawJSON: bothNullJSON,
            machineNameLookup: { $0 }
        )
        let card2 = try XCTUnwrap(frames.liveThreads().first(where: { $0.id == "env-1::thr-nsnull-2" }))
        let actualPrompt2Ms = Int64(((card2.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000.0).rounded())
        XCTAssertEqual(
            actualPrompt2Ms,
            expectedCreatedMs,
            "JSON null for both latestUserAuthoredMessageAt and latestUserMessageAt must use createdAt (never lastActivityAt)"
        )

        // When latestUserAuthoredMessageAt key is omitted (older host), fall through to latestUserMessageAt (never lastActivityAt).
        let omittedAuthoredJSON = """
        {"type":"card_changed","card":{"id":"thr-nsnull-3","title":"Omitted","status":"idle","createdAt":"2026-12-20T10:00:00Z","latestUserMessageAt":"2026-12-20T12:34:56Z","lastActivityAt":"2026-12-20T13:00:00Z","appliedSeq":7}}
        """
        frames.handleInboundFrame(environmentID: "env-1", socketID: "sock-1", rawJSON: omittedAuthoredJSON, machineNameLookup: { $0 })
        let card3 = try XCTUnwrap(frames.liveThreads().first(where: { $0.id == "env-1::thr-nsnull-3" }))
        let expectedUserMsgMs = try XCTUnwrap(LiveGoatCoreClientFrames.parseRFC3339Ms("2026-12-20T12:34:56Z"))
        XCTAssertEqual(Int64(((card3.lastPromptAt?.timeIntervalSince1970 ?? 0) * 1000.0).rounded()), expectedUserMsgMs)
    }
}
