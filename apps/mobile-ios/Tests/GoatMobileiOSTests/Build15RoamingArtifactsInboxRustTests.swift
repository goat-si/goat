import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Build15RoamingArtifactsInboxRustTests: XCTestCase {
    private final class SendableOnceFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var fired = false
        func tryFire() -> Bool {
            lock.withLock {
                guard !fired else { return false }
                fired = true
                return true
            }
        }
    }

    // MARK: - Wave A1 Test Doubles

    private final class RoamingSpyBridge: ForwardingTestBridge, PenRoamingBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _forgetPathsCount = 0
        private var _retireTunnelsCount = 0
        private var _noteNetworkChangedCount = 0
        private var _httpEvictions = 0
        private var _canceledOpens: [(socketID: String, generation: UInt64)] = []
        private var _closedSockets: [(socketID: String, reason: String)] = []
        private var _sentRawFrames: [(socketID: String, text: String)] = []
        private var _relaySocketIDs: Set<String> = []
        private var _failSendRawOnSockets: Set<String> = []
        private var _onStateChanged: (@Sendable () -> Void)?

        var forgetPathsCount: Int { lock.withLock { _forgetPathsCount } }
        var retireTunnelsCount: Int { lock.withLock { _retireTunnelsCount } }
        var noteNetworkChangedCount: Int { lock.withLock { _noteNetworkChangedCount } }
        var httpEvictions: Int { lock.withLock { _httpEvictions } }
        var statusProbes: Int { sentRawFrames.filter { $0.text.contains("probe-fg-") && $0.text.contains("subscribe_host_status") }.count }
        var canceledOpens: [(socketID: String, generation: UInt64)] { lock.withLock { _canceledOpens } }
        var closedSockets: [(socketID: String, reason: String)] { lock.withLock { _closedSockets } }
        var sentRawFrames: [(socketID: String, text: String)] { lock.withLock { _sentRawFrames } }

        func setOnStateChanged(_ handler: (@Sendable () -> Void)?) {
            lock.withLock { _onStateChanged = handler }
        }

        private func notifyStateChanged() {
            let handler = lock.withLock { _onStateChanged }
            handler?()
        }

        func markRelaySocket(_ socketID: String) {
            lock.withLock { _ = _relaySocketIDs.insert(socketID) }
        }

        func failSendRaw(on socketID: String) {
            lock.withLock { _ = _failSendRawOnSockets.insert(socketID) }
        }

        // MARK: PenRoamingBridgeProtocol

        func penForgetPaths() {
            lock.withLock { _forgetPathsCount += 1 }
        }

        @discardableResult
        func penRetireTunnels() -> UInt32 {
            lock.withLock {
                _retireTunnelsCount += 1
                return 1
            }
        }

        func noteDirectHintNetworkChanged() {
            lock.withLock { _noteNetworkChangedCount += 1 }
        }

        func evictIdleHttpSessions() { lock.withLock { _httpEvictions += 1 } }

        @discardableResult
        func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
            lock.withLock { _canceledOpens.append((socketID, generation)) }
            return true
        }

        func isSocketOnRelay(socketID: String) -> Bool {
            lock.withLock { _relaySocketIDs.contains(socketID) }
        }

        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
            notifyStateChanged()
        }
        func closeManagedSocket(socketID: String, reason: String) {
            lock.withLock { _closedSockets.append((socketID, reason)) }
            inner.closeManagedSocket(socketID: socketID, reason: reason)
            notifyStateChanged()
        }
        func sendRawText(socketID: String, text: String) throws {
            let shouldFail = lock.withLock { () -> Bool in
                _sentRawFrames.append((socketID, text))
                return _failSendRawOnSockets.contains(socketID)
            }
            notifyStateChanged()
            if shouldFail {
                throw GoatCoreError.rpcFailure(message: "socket broken pipe")
            }
            try inner.sendRawText(socketID: socketID, text: text)
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func setSocketCloseDetailHandler(
            _ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?
        ) {
            inner.setSocketCloseDetailHandler(handler)
        }
    }

    private func makeStore(envID: String = "env-roam-1", nodeID: String = "node-roam-1") -> NativePairedMachineStore {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: nodeID,
                displayName: "Mac Studio",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"],
                direct: ["100.64.0.10:8787"],
                hostAddress: "100.64.0.10:8787",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        return store
    }

    // MARK: - Wave A1 Tests: Roaming, cancelOpen, Background Redial Suppression, Foreground Zombie Probe

    func testNetworkTransitionResetsPenPathsRetiresTunnelsNotesHintsAndCancelsPendingDial() async throws {
        let bridge = RoamingSpyBridge()
        // Keep the dial in-flight (`pendingSocketIDByEnv`) rather than auto-connecting immediately.
        bridge.inner.openSocketHandler = { _, _, _ in
            NativeChangeBatch(changes: [], hasMore: false)
        }
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 10.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )

        // Start initial dial that remains pending (no connected event yet).
        _ = try await client.loadWorkspaceSnapshot()
        let firstOpen = try XCTUnwrap(bridge.inner.openedSockets.first)
        XCTAssertEqual(firstOpen.generation, 1)

        // Roam onto Wi-Fi / Tailscale (non-expensive satisfied path).
        client.handleNetworkPathSatisfied(isExpensive: false)
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()

        XCTAssertEqual(bridge.forgetPathsCount, 1, "Network transition must call penForgetPaths()")
        XCTAssertEqual(bridge.retireTunnelsCount, 1, "Network transition must call penRetireTunnels()")
        XCTAssertEqual(bridge.noteNetworkChangedCount, 1, "Network transition must call directHintCache.noteNetworkChanged()")
        XCTAssertEqual(bridge.canceledOpens.count, 1, "Superseded pending dial must invoke cancelOpen(socketId:generation:)")
        XCTAssertEqual(bridge.canceledOpens.first?.socketID, firstOpen.socketID)
        XCTAssertEqual(bridge.canceledOpens.first?.generation, firstOpen.generation)
        XCTAssertTrue(
            bridge.closedSockets.isEmpty,
            "Superseded pending dial must use cancelOpen instead of closeSocket when supported"
        )
        XCTAssertEqual(bridge.inner.openedSockets.count, 2, "Fresh dial must launch immediately after canceling pending dial")
        XCTAssertEqual(bridge.inner.openedSockets.last?.generation, 2)
    }

    func testNetworkTransitionToWiFiRecyclesRelaySocketForDirectRace() async throws {
        let bridge = RoamingSpyBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 10.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let firstSocket = try XCTUnwrap(bridge.inner.openedSockets.first).socketID
        bridge.markRelaySocket(firstSocket)
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Transition from cellular relay to Wi-Fi / Tailscale (non-expensive).
        client.handleNetworkPathSatisfied(isExpensive: false)
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()

        XCTAssertEqual(bridge.forgetPathsCount, 1)
        XCTAssertEqual(bridge.retireTunnelsCount, 1)
        XCTAssertEqual(bridge.noteNetworkChangedCount, 1)
        XCTAssertTrue(
            bridge.closedSockets.contains(where: { $0.socketID == firstSocket && $0.reason == "roaming-direct-upgrade" }),
            "Open cellular relay socket must recycle on Wi-Fi transition so direct race runs immediately"
        )
        XCTAssertEqual(bridge.inner.openedSockets.count, 2)
    }

    func testBackgroundSuppressesRedialsUntilForegroundResume() async throws {
        let bridge = RoamingSpyBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 0.05,
            reconnectMaxDelaySeconds: 0.20,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let firstSocket = try XCTUnwrap(bridge.inner.openedSockets.first).socketID
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Enter background, then drop socket and fire a network change while backgrounded.
        client.handleSceneDidEnterBackground()
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        client.handleNetworkPathSatisfied(isExpensive: false)
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()

        XCTAssertFalse(client.hasPendingReconnectTimerForTesting, "Backgrounded client must not schedule reconnect backoff timers")
        XCTAssertEqual(bridge.inner.openedSockets.count, 1, "Backgrounded client must suppress redials")

        // Return to foreground: path reset runs and offline machine immediately redials.
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()

        XCTAssertGreaterThanOrEqual(bridge.forgetPathsCount, 2)
        XCTAssertGreaterThanOrEqual(bridge.retireTunnelsCount, 2)
        XCTAssertGreaterThanOrEqual(bridge.noteNetworkChangedCount, 2)
        XCTAssertEqual(bridge.inner.openedSockets.count, 2, "Foreground resume must immediately redial suppressed machine")
    }

    /// P0-1 regression: `GoatAppRootView` calls `handleSceneDidBecomeActive()` before `reportPresence(for: .active)`
    /// flips `presenceAndPush.currentPresence().visible` from `false` to `true`. Redial must NOT be dropped.
    func testForegroundResumeRedialsEvenBeforeReportPresenceFlipsVisibleTrue() async throws {
        let bridge = RoamingSpyBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 10.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let firstSocket = try XCTUnwrap(bridge.inner.openedSockets.first).socketID
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Mirror `GoatAppRootView` background transition: presence becomes `visible: false` + background hook.
        client.updateClientPresence(ClientPresenceState(focused: false, visible: false, mode: "bots"))
        client.handleSceneDidEnterBackground()
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "disconnected", detail: "closeCode=1006")],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        XCTAssertEqual(bridge.inner.openedSockets.count, 1, "Redial must remain suppressed while backgrounded")

        // Mirror `GoatAppRootView` foreground order: `handleSceneDidBecomeActive()` fires BEFORE `reportPresence(visible: true)`.
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()

        XCTAssertEqual(
            bridge.inner.openedSockets.count,
            2,
            "Foreground resume must redial immediately even while stale background presence is still visible=false"
        )
    }

    func testForegroundResumeProbesRemainingSocketAndRecyclesZombieOnTimeout() async throws {
        let bridge = RoamingSpyBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 10.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )
        client.setForegroundProbeTimeoutForTesting(0.08)

        _ = try await client.loadWorkspaceSnapshot()
        let firstSocket = try XCTUnwrap(bridge.inner.openedSockets.first).socketID
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Short background (<30s): socket remains in socketIDByEnv.
        let recycled = expectation(description: "zombie socket recycled and redialed")
        let gate = SendableOnceFlag()
        bridge.setOnStateChanged {
            let done = bridge.closedSockets.contains(where: { $0.socketID == firstSocket && $0.reason == "zombie-probe-timeout" })
                && bridge.inner.openedSockets.count >= 2
            if done, gate.tryFire() { recycled.fulfill() }
        }
        defer { bridge.setOnStateChanged(nil) }

        client.handleSceneDidEnterBackground()
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()

        // Confirm liveness probe frame was sent.
        let probeFrame = bridge.sentRawFrames.first { entry in
            entry.socketID == firstSocket && entry.text.contains("\"subscribe_host_status\"") && entry.text.contains("probe-fg-")
        }
        XCTAssertNotNil(probeFrame, "Foreground resume after short background must send subscribe_host_status liveness probe")

        // Await deterministic zombie probe timeout -> teardown + immediate redial.
        await fulfillment(of: [recycled], timeout: 2.0)
        await client.waitForDrainIdle()

        XCTAssertTrue(
            bridge.closedSockets.contains(where: { $0.socketID == firstSocket && $0.reason == "zombie-probe-timeout" }),
            "Unresponsive socket after short background must be torn down as zombie"
        )
        XCTAssertEqual(bridge.inner.openedSockets.count, 2, "Zombie socket teardown must trigger immediate redial")
    }

    func testForegroundResumeProbeKeepsHealthySocketAndUnsubscribes() async throws {
        let bridge = RoamingSpyBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(),
            reconnectBaseDelaySeconds: 10.0,
            reconnectMaxDelaySeconds: 30.0,
            enableNetworkMonitor: false
        )
        client.setForegroundProbeTimeoutForTesting(0.15)

        _ = try await client.loadWorkspaceSnapshot()
        let firstSocket = try XCTUnwrap(bridge.inner.openedSockets.first).socketID
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-roam-1", socketID: firstSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        client.handleSceneDidEnterBackground()
        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()

        // Host replies with `host_status` proving socket is alive.
        let unsubscribed = expectation(description: "probe unsubscribed after host_status")
        let gate = SendableOnceFlag()
        bridge.setOnStateChanged {
            let done = bridge.sentRawFrames.contains(where: {
                $0.socketID == firstSocket && $0.text.contains("\"unsubscribe\"") && $0.text.contains("probe-fg-")
            })
            if done, gate.tryFire() { unsubscribed.fulfill() }
        }
        defer { bridge.setOnStateChanged(nil) }

        bridge.inner.emitInboundFrame(
            environmentID: "env-roam-1",
            socketID: firstSocket,
            rawJSON: #"{"type":"host_status","status":{"version":"2.0.0"}}"#
        )
        await fulfillment(of: [unsubscribed], timeout: 2.0)
        await client.waitForDrainIdle()

        XCTAssertFalse(client.hasActiveForegroundProbeForTesting, "Satisfied foreground probe must cancel and clear its active timeout")
        XCTAssertFalse(
            bridge.closedSockets.contains(where: { $0.socketID == firstSocket }),
            "Healthy socket that answers foreground liveness probe must NOT be torn down"
        )
        XCTAssertEqual(bridge.inner.openedSockets.count, 1)
        XCTAssertTrue(
            bridge.sentRawFrames.contains(where: { $0.socketID == firstSocket && $0.text.contains("\"unsubscribe\"") && $0.text.contains("probe-fg-") }),
            "Satisfied foreground liveness probe must unsubscribe its temporary probe subId"
        )
    }

    // MARK: - Recovery that waits in the queue

    private func connectedClient(_ bridge: RoamingSpyBridge) async throws -> (client: LiveGoatCoreClient, socket: String) {
        let client = LiveGoatCoreClient(
            bridge: bridge, machineStore: makeStore(), reconnectBaseDelaySeconds: 10, reconnectMaxDelaySeconds: 30, enableNetworkMonitor: false
        )
        client.setForegroundProbeTimeoutForTesting(60)
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        return (client, try XCTUnwrap(bridge.inner.openedSockets.first).socketID)
    }

    private func settle(_ client: LiveGoatCoreClient, whileQueued events: () -> Void = {}) async {
        client.reconnectQueue.suspend()
        events()
        client.reconnectQueue.resume()
        for _ in 0..<2 { await client.waitForDrainIdle() }
    }

    func testAResumeOvertakenByTheBackgroundDoesNothingAndTheNextOneDoesItsWork() async throws {
        for isDown in [false, true] {
            let bridge = RoamingSpyBridge(), (client, socket) = try await connectedClient(bridge)
            client.handleSceneDidEnterBackground(at: Date().addingTimeInterval(-600))
            if isDown {
                bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
                    environmentID: "env-roam-1", socketID: socket, state: "disconnected", detail: "closeCode=1006"
                )], hasMore: false))
                await client.waitForDrainIdle()
            } else {
                bridge.markRelaySocket(socket)
                client.handleNetworkPathSatisfied(isExpensive: false)
            }
            await settle(client) {
                client.handleSceneDidBecomeActive()
                client.handleSceneDidEnterBackground()
            }
            XCTAssertEqual(bridge.inner.openedSockets.count, 1, "down \(isDown)")
            XCTAssertEqual(bridge.closedSockets.count, 0)
            XCTAssertEqual(bridge.statusProbes, 0)

            await settle(client) { client.handleSceneDidBecomeActive() }
            XCTAssertEqual(bridge.closedSockets.map(\.reason), isDown ? [] : ["roaming-direct-upgrade"], "The upgrade is still owed")
            XCTAssertEqual(bridge.inner.openedSockets.count, 2)
            client.handleSceneDidEnterBackground()
        }
    }

    func testAQueuedProbeIsNotSentFromTheBackground() async throws {
        let bridge = RoamingSpyBridge(), (client, _) = try await connectedClient(bridge)
        client.handleSceneDidEnterBackground(at: Date().addingTimeInterval(-600))
        await settle(client) {
            client.handleSceneDidBecomeActive()
            client.handleSceneDidEnterBackground()
        }
        XCTAssertEqual(bridge.statusProbes, 0)
        XCTAssertFalse(client.hasActiveForegroundProbeForTesting)
        await settle(client) { client.handleSceneDidBecomeActive() }
        XCTAssertEqual(bridge.statusProbes, 1)
        client.handleSceneDidEnterBackground()
    }

    func testAPathChangeSkippedInTheBackgroundStillLeavesTheRelayLater() async throws {
        let bridge = RoamingSpyBridge(), (client, socket) = try await connectedClient(bridge)
        bridge.markRelaySocket(socket)
        await settle(client) {
            client.handleNetworkPathSatisfied(isExpensive: false)
            client.handleSceneDidEnterBackground()
        }
        XCTAssertEqual(bridge.closedSockets.count, 0)
        await settle(client) { client.handleSceneDidBecomeActive() }
        XCTAssertEqual(bridge.closedSockets.map(\.reason), ["roaming-direct-upgrade"])
        client.handleSceneDidEnterBackground()
    }

    /// The phone was on Wi-Fi for a moment and is on cellular, or on something unknown, when the work runs.
    func testABriefWiFiStopKeepsTheRelay() async throws {
        for last in [true, nil] as [Bool?] {
            for isAway in [false, true] {
                let bridge = RoamingSpyBridge(), (client, socket) = try await connectedClient(bridge)
                bridge.markRelaySocket(socket)
                if isAway { client.handleSceneDidEnterBackground() }
                await settle(client) {
                    client.handleNetworkPathSatisfied(isExpensive: false)
                    client.handleNetworkPathSatisfied(isExpensive: last)
                    if isAway { client.handleSceneDidBecomeActive() }
                }
                XCTAssertEqual(bridge.closedSockets.count, 0, "last \(String(describing: last)) away \(isAway)")
                XCTAssertEqual(bridge.inner.openedSockets.count, 1)
                client.handleSceneDidEnterBackground()
            }
        }
    }

    func testEachPathChangeEvictsTheHttpSessionsOnce() async throws {
        let bridge = RoamingSpyBridge(), (client, _) = try await connectedClient(bridge)
        client.connectionRecovery.updateIntervals { $0.settleDeadline = 0.05 }
        await settle(client) { client.handleNetworkPathSatisfied(isExpensive: true) }
        XCTAssertEqual(bridge.httpEvictions, 1)
        client.handleSceneDidEnterBackground()
        client.handleNetworkPathSatisfied(isExpensive: false)
        XCTAssertEqual(bridge.httpEvictions, 2)
        await settle(client) { client.handleSceneDidBecomeActive() }
        await client.forceReconnectAndRefresh()
        XCTAssertEqual(bridge.httpEvictions, 2, "Neither a return nor a refresh is a path change")
        client.handleSceneDidEnterBackground()
    }

    // MARK: - Wave A5 Tests: Offline Artifacts Persistence via CacheShellHandle KV

    private func sampleRecord(
        _ id: String,
        title: String = "Report",
        kind: String = "markdown",
        version: Int = 2,
        updatedAt: Date = Date(timeIntervalSince1970: 1_750_000_000)
    ) -> ArtifactRecord {
        ArtifactRecord(
            artifactId: id,
            title: title,
            kind: kind,
            latestVersion: version,
            latestVersionId: "\(id)-v\(version)",
            updatedAt: updatedAt,
            createdAt: Date(timeIntervalSince1970: 1_749_000_000),
            starred: true,
            versionCount: version,
            pinnedCount: 1
        )
    }

    private func sampleDetail(
        _ id: String,
        title: String = "Report",
        pinned: Bool = true
    ) -> ArtifactDetail {
        let rec = sampleRecord(id, title: title)
        let v1 = ArtifactVersionRecord(
            artifactId: id,
            version: 1,
            versionId: "\(id)-v1",
            contentSha256: "sha-\(id)-1",
            rawBytes: 42,
            pinned: false,
            change: "Initial",
            createdAt: Date(timeIntervalSince1970: 1_749_000_000)
        )
        let v2 = ArtifactVersionRecord(
            artifactId: id,
            version: 2,
            versionId: "\(id)-v2",
            contentSha256: "sha-\(id)-2",
            rawBytes: 84,
            pinned: pinned,
            change: "Updated",
            createdAt: Date(timeIntervalSince1970: 1_750_000_000)
        )
        return ArtifactDetail(artifact: rec, versions: [v1, v2])
    }

    @MainActor
    func testOfflineArtifactsSurviveColdRestartForListDetailAndTextWithCachedBadge() async throws {
        let sharedKV = InMemoryArtifactKVBackend()
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let envID = "env-offline-art"
        let detail = sampleDetail("art_persisted_1", title: "Offline Survival Report", pinned: true)

        // Session 1: persist list, detail, and text via GoatArtifactRustStore backed by sharedKV.
        do {
            let store1 = GoatArtifactRustStore(persistentBackend: sharedKV)
            store1.applyListSnapshot(environmentID: envID, records: [detail.artifact], complete: true, nowMs: nowMs)
            store1.applyDetailModel(environmentID: envID, detail: detail, nowMs: nowMs)
            store1.putText(
                environmentID: envID,
                artifactID: detail.artifact.artifactId,
                versionID: detail.versions[1].versionId,
                contentSha256: detail.versions[1].contentSha256,
                text: "# Offline Survival Report\n\nPersisted across cold restart.",
                nowMs: nowMs
            )
        }

        // Session 2 (cold restart): brand new GoatArtifactRustStore pointing at same KV (ArtifactRecordCache stays
        // in-memory on @MainActor while ArtifactViewerModel hydrates off-MainActor from persistent KV).
        let store2 = GoatArtifactRustStore(persistentBackend: sharedKV)
        let recordCache = ArtifactRecordCache()
        XCTAssertNil(recordCache.record(machineID: envID, artifactID: "art_persisted_1"), "Fresh @MainActor ArtifactRecordCache must not perform synchronous SQLite I/O")

        let offlineClient = OfflineCachedArtifactsTestClient(store: store2, nowMs: nowMs + 60_000)

        let browser = ArtifactsBrowserModel(client: offlineClient, machineID: envID, machineLabel: "Studio Mac")
        await browser.loadList(connected: false)
        guard case .ready(let records, .cached) = browser.listState else {
            return XCTFail("Expected .ready(.cached) offline after cold restart, got \(browser.listState)")
        }
        XCTAssertEqual(records.map(\.artifactId), ["art_persisted_1"])
        XCTAssertTrue(browser.pinnedIDs.contains("art_persisted_1"))

        let viewer = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: envID, machineLabel: "Studio Mac", artifactID: "art_persisted_1"),
            client: offlineClient
        )
        await viewer.start(connected: false, connecting: false)
        XCTAssertEqual(viewer.artifact?.title, "Offline Survival Report")
        guard case .cached = viewer.detailSource else {
            return XCTFail("Expected cached detailSource offline, got \(viewer.detailSource)")
        }
        XCTAssertEqual(viewer.version, 2)
        guard case .ready(let text, .cached) = viewer.text else {
            return XCTFail("Expected .ready(.cached) text offline after cold restart, got \(viewer.text)")
        }
        XCTAssertEqual(text, "# Offline Survival Report\n\nPersisted across cold restart.")
        XCTAssertFalse(viewer.writable, "Cached offline artifact must be read-only")

        // P1-2 regression: `.notFound` evicts the single item and clears viewer state; `.denied` purges env cache.
        offlineClient.getError = .notFound(message: "artifact_not_found")
        await viewer.start(connected: true, connecting: false)
        // The viewer clears itself at once and evicts the stored copy in a task of its own.
        await waitUntilPolled("evicting the removed artifact") {
            store2.cachedDetail(environmentID: envID, artifactID: "art_persisted_1", nowMs: nowMs + 60_000) == nil
        }
        XCTAssertNil(viewer.artifact, "stop(after: .notFound) must clear stale viewer artifact")
        XCTAssertNil(viewer.detail, "stop(after: .notFound) must clear stale viewer detail")
        XCTAssertEqual(viewer.text, .unavailable(message: nil))
        XCTAssertNil(store2.cachedDetail(environmentID: envID, artifactID: "art_persisted_1", nowMs: nowMs + 60_000))

        // Re-seed and confirm `.denied` purges the entire environment cache.
        store2.applyListSnapshot(environmentID: envID, records: [detail.artifact], complete: true, nowMs: nowMs)
        store2.applyDetailModel(environmentID: envID, detail: detail, nowMs: nowMs)
        offlineClient.listError = .denied(message: "permission_denied")
        await browser.loadList(connected: true)
        XCTAssertEqual(browser.listState, .error(message: ""))
        XCTAssertNil(store2.cachedList(environmentID: envID, nowMs: nowMs + 60_000), ".denied must purge cached list")
        XCTAssertNil(store2.cachedDetail(environmentID: envID, artifactID: "art_persisted_1", nowMs: nowMs + 60_000), ".denied must purge cached details")
    }

    func testArtifactPersistentCacheEnforcesBounds32Details16Texts1MiBSingle1MiBTotalAnd7DayTTL() {
        let kv = InMemoryArtifactKVBackend()
        let cache = ArtifactPersistentCache(backend: kv)
        let envID = "env-bounds"
        let baseNow: Int64 = 1_760_000_000_000

        // 1. Detail LRU cap = 32.
        for i in 1...35 {
            cache.writeDetail(environmentID: envID, detail: sampleDetail("det-\(i)", title: "Detail \(i)"), nowMs: baseNow + Int64(i))
        }
        XCTAssertNil(cache.readDetail(environmentID: envID, artifactID: "det-1", nowMs: baseNow + 100))
        XCTAssertNil(cache.readDetail(environmentID: envID, artifactID: "det-3", nowMs: baseNow + 100))
        XCTAssertNotNil(cache.readDetail(environmentID: envID, artifactID: "det-4", nowMs: baseNow + 100))
        XCTAssertNotNil(cache.readDetail(environmentID: envID, artifactID: "det-35", nowMs: baseNow + 100))

        // 2. Single text cap = 1 MiB (rejected without evicting prior entries).
        cache.writeText(environmentID: envID, artifactID: "a", versionID: "v1", contentSha256: "s1", text: "keep-me", nowMs: baseNow)
        let oversized = String(repeating: "x", count: ArtifactPersistentCache.maxTextBytes + 1)
        let storedOversized = cache.writeText(environmentID: envID, artifactID: "big", versionID: "v1", contentSha256: "sb", text: oversized, nowMs: baseNow + 1)
        XCTAssertFalse(storedOversized, "Text exceeding 1 MiB must not be persisted")
        XCTAssertEqual(cache.readText(environmentID: envID, artifactID: "a", versionID: "v1", contentSha256: "s1", nowMs: baseNow + 2)?.value, "keep-me")

        // 3. Max texts per env = 16 (LRU oldest evicted).
        for i in 1...18 {
            XCTAssertTrue(cache.writeText(
                environmentID: envID,
                artifactID: "t-\(i)",
                versionID: "v1",
                contentSha256: "sha-\(i)",
                text: "body-\(i)",
                nowMs: baseNow + Int64(i)
            ))
        }
        XCTAssertNil(cache.readText(environmentID: envID, artifactID: "a", versionID: "v1", contentSha256: "s1", nowMs: baseNow + 100))
        XCTAssertNil(cache.readText(environmentID: envID, artifactID: "t-2", versionID: "v1", contentSha256: "sha-2", nowMs: baseNow + 100))
        XCTAssertEqual(cache.readText(environmentID: envID, artifactID: "t-3", versionID: "v1", contentSha256: "sha-3", nowMs: baseNow + 100)?.value, "body-3")
        XCTAssertEqual(cache.readText(environmentID: envID, artifactID: "t-18", versionID: "v1", contentSha256: "sha-18", nowMs: baseNow + 100)?.value, "body-18")

        // 4. Total text bytes per env = 1 MiB (3 x 400 KiB evicts oldest so total <= 1 MiB).
        let chunkEnv = "env-total-bytes"
        let chunk400K = String(repeating: "a", count: 400 * 1024)
        XCTAssertTrue(cache.writeText(environmentID: chunkEnv, artifactID: "c1", versionID: "v1", contentSha256: "s1", text: chunk400K, nowMs: baseNow))
        XCTAssertTrue(cache.writeText(environmentID: chunkEnv, artifactID: "c2", versionID: "v1", contentSha256: "s2", text: chunk400K, nowMs: baseNow + 1))
        XCTAssertTrue(cache.writeText(environmentID: chunkEnv, artifactID: "c3", versionID: "v1", contentSha256: "s3", text: chunk400K, nowMs: baseNow + 2))
        XCTAssertNil(cache.readText(environmentID: chunkEnv, artifactID: "c1", versionID: "v1", contentSha256: "s1", nowMs: baseNow + 3), "Oldest 400 KiB entry must evict to enforce 1 MiB per-env budget")
        XCTAssertNotNil(cache.readText(environmentID: chunkEnv, artifactID: "c2", versionID: "v1", contentSha256: "s2", nowMs: baseNow + 3))
        XCTAssertNotNil(cache.readText(environmentID: chunkEnv, artifactID: "c3", versionID: "v1", contentSha256: "s3", nowMs: baseNow + 3))

        // 5. Complete list write prunes deleted artifacts; incomplete list write preserves unlisted ones.
        let pruneEnv = "env-prune"
        let recA = sampleRecord("keep-a")
        let recB = sampleRecord("gone-b")
        cache.writeList(environmentID: pruneEnv, records: [recA, recB], complete: true, nowMs: baseNow)
        cache.writeDetail(environmentID: pruneEnv, detail: sampleDetail("gone-b"), nowMs: baseNow)
        cache.writeText(environmentID: pruneEnv, artifactID: "gone-b", versionID: "gone-b-v2", contentSha256: "sha-gone-b-2", text: "bye", nowMs: baseNow)

        cache.writeList(environmentID: pruneEnv, records: [recA], complete: false, nowMs: baseNow + 10)
        XCTAssertEqual(cache.readList(environmentID: pruneEnv, nowMs: baseNow + 11)?.value.map(\.artifactId), ["keep-a", "gone-b"])
        XCTAssertNotNil(cache.readDetail(environmentID: pruneEnv, artifactID: "gone-b", nowMs: baseNow + 11))

        cache.writeList(environmentID: pruneEnv, records: [recA], complete: true, nowMs: baseNow + 20)
        XCTAssertEqual(cache.readList(environmentID: pruneEnv, nowMs: baseNow + 21)?.value.map(\.artifactId), ["keep-a"])
        XCTAssertNil(cache.readDetail(environmentID: pruneEnv, artifactID: "gone-b", nowMs: baseNow + 21))
        XCTAssertNil(cache.readText(environmentID: pruneEnv, artifactID: "gone-b", versionID: "gone-b-v2", contentSha256: "sha-gone-b-2", nowMs: baseNow + 21))

        // 6. 7-day TTL expiration.
        let afterSevenDays = baseNow + ArtifactPersistentCache.defaultTTLMs + 1_000
        XCTAssertNil(cache.readList(environmentID: pruneEnv, nowMs: afterSevenDays), "Cached list must expire after 7-day TTL")
        XCTAssertNil(cache.readText(environmentID: chunkEnv, artifactID: "c3", versionID: "v1", contentSha256: "s3", nowMs: afterSevenDays), "Cached text must expire after 7-day TTL")
    }
}

private final class OfflineCachedArtifactsTestClient: GoatArtifactsClientProtocol, @unchecked Sendable {
    let store: GoatArtifactRustStore
    let nowMs: Int64
    private let lock = NSLock()
    private var _listError: ArtifactsClientError?
    private var _getError: ArtifactsClientError?

    var listError: ArtifactsClientError? {
        get { lock.withLock { _listError } }
        set { lock.withLock { _listError = newValue } }
    }
    var getError: ArtifactsClientError? {
        get { lock.withLock { _getError } }
        set { lock.withLock { _getError = newValue } }
    }

    init(store: GoatArtifactRustStore, nowMs: Int64) {
        self.store = store
        self.nowMs = nowMs
    }

    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        if let err = listError { throw err }
        throw ArtifactsClientError.notConnected
    }
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        if let err = getError { throw err }
        throw ArtifactsClientError.notConnected
    }
    func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText { throw ArtifactsClientError.notConnected }
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.notConnected }
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { throw ArtifactsClientError.notConnected }
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.notConnected }
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { throw ArtifactsClientError.notConnected }
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { throw ArtifactsClientError.notConnected }

    func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)? {
        store.cachedList(environmentID: machineID, nowMs: nowMs)
    }
    func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)? {
        store.cachedDetail(environmentID: machineID, artifactID: artifactID, nowMs: nowMs)
    }
    func cachedArtifactText(machineID: String, artifactID: String, versionID: String, contentSha256: String) async -> (text: String, savedAt: Date)? {
        store.cachedTextEntry(environmentID: machineID, artifactID: artifactID, versionID: versionID, contentSha256: contentSha256, nowMs: nowMs)
    }
    func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String> {
        store.cachedPinnedIDs(environmentID: machineID, records: records, nowMs: nowMs)
    }
    func clearCachedArtifacts(machineID: String) async {
        _ = store.clearEnvironment(environmentID: machineID)
    }
    func removeCachedArtifact(machineID: String, artifactID: String) async {
        _ = store.removeArtifact(environmentID: machineID, artifactID: artifactID)
    }
}
