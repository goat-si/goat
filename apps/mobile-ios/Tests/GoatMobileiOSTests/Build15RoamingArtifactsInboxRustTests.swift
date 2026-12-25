import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 15 Wave A + B1 regression suite (red-first):
/// - Wave A1: Roaming path recovery (`penForgetPaths`, `penRetireTunnels`, `noteDirectHintNetworkChanged`),
///   `cancelOpen(socketId:generation:)` on superseded pending dials, foreground zombie-socket liveness probe,
///   and background redial suppression.
/// - Wave A5: Offline artifacts disk persistence (`ArtifactPersistentCache` / Rust `CacheShellHandle` KV
///   with 32-detail cap, 16-text / 512 KiB single / 1 MiB total caps, and 7-day TTL) surviving cold restarts.
/// - Wave B1: Delegated inbox frame projection (`WireInboxItemProjection` / Rust `wireProjectInboxItem`)
///   preserving 5-kind parity, `usage_limit` drop, `codex-hooks`, `routedToParent`, `escalation`, and
///   `unlistedApprovals` badge accounting.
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

    private final class RoamingSpyBridge: NativeClientBridgeProtocol, PenRoamingBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _forgetPathsCount = 0
        private var _retireTunnelsCount = 0
        private var _noteNetworkChangedCount = 0
        private var _canceledOpens: [(socketID: String, generation: UInt64)] = []
        private var _closedSockets: [(socketID: String, reason: String)] = []
        private var _sentRawFrames: [(socketID: String, text: String)] = []
        private var _relaySocketIDs: Set<String> = []
        private var _failSendRawOnSockets: Set<String> = []
        private var _onStateChanged: (@Sendable () -> Void)?

        var forgetPathsCount: Int { lock.withLock { _forgetPathsCount } }
        var retireTunnelsCount: Int { lock.withLock { _retireTunnelsCount } }
        var noteNetworkChangedCount: Int { lock.withLock { _noteNetworkChangedCount } }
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

        @discardableResult
        func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
            lock.withLock { _canceledOpens.append((socketID, generation)) }
            return true
        }

        func isSocketOnRelay(socketID: String) -> Bool {
            lock.withLock { _relaySocketIDs.contains(socketID) }
        }

        // MARK: NativeClientBridgeProtocol Forwarding

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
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
        func sendRpcRequest(
            socketID: String,
            environmentID: String,
            method: String,
            paramsJSON: String,
            clientRequestID: String?,
            timeoutMs: UInt64?
        ) throws -> String {
            try inner.sendRpcRequest(
                socketID: socketID,
                environmentID: environmentID,
                method: method,
                paramsJSON: paramsJSON,
                clientRequestID: clientRequestID,
                timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(
            socketID: String,
            environmentID: String,
            topic: String,
            paramsJSON: String?,
            cursor: String?
        ) throws {
            try inner.subscribeTopic(
                socketID: socketID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: cursor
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
            entryID: String,
            clientRequestID: String,
            environmentID: String,
            scopeID: String,
            kind: NativeOutboxKind,
            payloadJSON: String,
            attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID,
                clientRequestID: clientRequestID,
                environmentID: environmentID,
                scopeID: scopeID,
                kind: kind,
                payloadJSON: payloadJSON,
                attachmentPaths: attachmentPaths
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
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "host_status", "subId": try XCTUnwrap(bridge.sentRawFrames.compactMap { probeSubID(ofQuestion: $0.text) }.last),
            ])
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

    /// P1-4 regression: hitting the 20-page cap with a non-empty `nextCursor` must mark `complete = false`
    /// so previously cached artifacts beyond page 20 are NOT pruned.
    func testListArtifactsTwentyPageTruncationPreservesUnlistedCachedArtifacts() async throws {
        let bridge = RoamingSpyBridge()
        let envID = "env-art-20pages"
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: makeStore(envID: envID, nodeID: "node-art-20pages"),
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.inner.openedSockets.first?.socketID)
        bridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: socket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        // Seed an artifact that would live on page 21+.
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let page21Detail = sampleDetail("art_page_21", title: "Page 21 Artifact")
        GoatArtifactRustStore.shared.applyListSnapshot(environmentID: envID, records: [page21Detail.artifact], complete: true, nowMs: nowMs)
        GoatArtifactRustStore.shared.applyDetailModel(environmentID: envID, detail: page21Detail, nowMs: nowMs)
        defer { _ = GoatArtifactRustStore.shared.clearEnvironment(environmentID: envID) }

        let pageCounter = SendableCounter()
        bridge.inner.rpcResponder = { method, _ in
            guard method == "artifact_list" else { return (true, "{}", nil) }
            let idx = pageCounter.increment()
            let json = """
            {"artifactList":{"artifacts":[{"artifactId":"art_p\(idx)","title":"Page \(idx)","kind":"markdown","latestVersion":1,"latestVersionId":"v1","createdAtMs":\(nowMs),"updatedAtMs":\(nowMs),"starred":false}],"nextCursor":"cursor-\(idx)"}}
            """
            return (true, json, nil)
        }

        let listed = try await client.listArtifacts(machineID: envID)
        XCTAssertEqual(listed.count, 20)
        let cachedList = await client.cachedArtifactsList(machineID: envID)
        XCTAssertTrue(
            cachedList?.records.contains(where: { $0.artifactId == "art_page_21" }) == true,
            "20-page truncation with non-empty nextCursor must not prune page 21+ cached artifacts"
        )
        let cachedPage21Detail = await client.cachedArtifactDetail(machineID: envID, artifactID: "art_page_21")
        XCTAssertNotNil(cachedPage21Detail, "Page 21+ cached detail must survive 20-page truncated list")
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

    // MARK: - Wave B1 Tests: Delegated Rust wire_project_inbox_item Parity

    func testInboxFrameProjectionCoversAllFiveKindsDropsUsageLimitAndDelegatesWireProjection() throws {
        let frames = LiveGoatCoreClientFrames()
        let nowMs: Int64 = 1_760_000_000_000

        // 1. usage_limit MUST be dropped.
        let usageLimit: [String: Any] = [
            "id": "ul-1",
            "source": "pending_request",
            "kind": "usage_limit",
            "status": "open",
            "title": "Limit hit",
            "pending": ["threadId": "thr-1", "requestId": "req-ul"],
        ]
        XCTAssertNil(frames.parseDecisionItem(usageLimit, environmentID: "env-1", envName: "Studio", nowMs: nowMs))

        // 2. Approval with acceptAlways, externalSendWarning, routedToParent, escalation.
        let approvalObj: [String: Any] = [
            "id": "apr-1",
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "title": "Deploy prod",
            "routedTo": "parent",
            "externalSendWarning": "External webhook",
            "escalation": ["by": "Worker", "reason": "Needs signoff"],
            "from": ["threadId": "thr-2", "threadTitle": "Release", "parentThreadTitle": "Coordinator"],
            "pending": [
                "threadId": "thr-2",
                "requestId": "req-apr-1",
                "approval": [
                    "prompt": "Run deploy script?",
                    "options": [
                        ["decision": "accept", "label": "Allow once"],
                        ["decision": "acceptAlways", "label": "Always allow"],
                        ["decision": "decline", "label": "Decline"],
                    ],
                ],
            ],
        ]
        let (aprItem, aprMeta) = try XCTUnwrap(frames.parseDecisionItem(approvalObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(aprItem.kind, .approval)
        XCTAssertTrue(aprItem.canOperate)
        XCTAssertFalse(aprItem.requiresBiometricApproval)
        XCTAssertTrue(aprItem.routedToParent)
        XCTAssertEqual(aprItem.parentTitle, "Coordinator")
        XCTAssertEqual(aprItem.escalation, InboxEscalation(by: "Worker", reason: "Needs signoff"))
        XCTAssertEqual(aprItem.approval?.externalSendWarning, "External webhook")
        XCTAssertEqual(aprItem.approval?.options.map(\.decision), [.accept, .decline], "the host refuses acceptAlways for an approval")
        XCTAssertEqual(aprMeta.requestID, "req-apr-1")

        // 3. codex-hooks notice is non-operable (must open thread instead).
        let codexHooksObj: [String: Any] = [
            "id": "apr-hooks",
            "source": "pending_request",
            "kind": "approval",
            "status": "open",
            "title": "Review Codex hooks",
            "pending": [
                "threadId": "thr-hooks",
                "requestId": "req-hooks",
                "approval": ["kind": "codex-hooks", "prompt": "Trust repo hooks"],
            ],
        ]
        let (hooksItem, _) = try XCTUnwrap(frames.parseDecisionItem(codexHooksObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(hooksItem.kind, .approval)
        XCTAssertFalse(hooksItem.canOperate, "codex-hooks notice must be non-operable per Rust wire_project_inbox_item")

        // 4. Question (user_input) honoring explicit allowCustomAnswer=false AND defaulting omitted to true (P1-6).
        let questionObj: [String: Any] = [
            "id": "q-1",
            "source": "pending_request",
            "kind": "question",
            "status": "open",
            "pending": [
                "threadId": "thr-q",
                "requestId": "req-q",
                "questions": [
                    [
                        "id": "q-env",
                        "question": "Which region?",
                        "allowCustomAnswer": false,
                        "options": [["label": "us-west", "value": "usw"]],
                    ],
                    [
                        "id": "q-default",
                        "question": "Any notes?",
                        "options": [["label": "None", "value": "none"]],
                    ],
                ],
            ],
        ]
        let (qItem, _) = try XCTUnwrap(frames.parseDecisionItem(questionObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(qItem.kind, .userInput)
        XCTAssertEqual(qItem.questions.first?.allowsCustomAnswer, false)
        XCTAssertEqual(qItem.questions.last?.allowsCustomAnswer, true, "Omitted allowCustomAnswer must default to true (RN allowCustomAnswer !== false)")
        XCTAssertTrue(qItem.canOperate)

        // 5. Durable decision with recommended option.
        let decisionObj: [String: Any] = [
            "id": "dec-1",
            "source": "decision",
            "kind": "decision",
            "status": "open",
            "title": "Ship Build 15?",
            "context": "All checks green",
            "recommended": "ship",
            "options": [["id": "ship", "label": "Ship now", "consequence": "Uploads to TF"]],
            "from": ["threadId": "thr-dec"],
        ]
        let (decItem, decMeta) = try XCTUnwrap(frames.parseDecisionItem(decisionObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(decItem.kind, .decision)
        XCTAssertEqual(decItem.decision?.recommendedOptionID, "ship")
        XCTAssertTrue(decItem.canOperate)
        XCTAssertEqual(decMeta.requestID, "dec-1")

        // 6. Handoff with tagged target.kind == "desktop".
        let handoffObj: [String: Any] = [
            "id": "ho-1",
            "source": "pending_request",
            "kind": "handoff",
            "status": "open",
            "pending": [
                "threadId": "thr-ho",
                "requestId": "req-ho",
                "handoff": [
                    "title": "Approve macOS dialog",
                    "reason": "Accessibility prompt",
                    "target": ["kind": "desktop", "controlId": "ctrl-1"],
                    "canCancel": true,
                ],
            ],
        ]
        let (hoItem, _) = try XCTUnwrap(frames.parseDecisionItem(handoffObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(hoItem.kind, .handoff)
        XCTAssertEqual(hoItem.handoff?.target, .desktop)
        XCTAssertTrue(hoItem.canOperate)

        // 7. Secret request.
        let secretObj: [String: Any] = [
            "id": "sec-1",
            "source": "pending_request",
            "kind": "secret",
            "status": "open",
            "pending": [
                "threadId": "thr-sec",
                "requestId": "req-sec",
                "secret": ["label": "API Token", "reason": "Deploy auth", "kind": "login"],
            ],
        ]
        let (secItem, secMeta) = try XCTUnwrap(frames.parseDecisionItem(secretObj, environmentID: "env-1", envName: "Studio", nowMs: nowMs))
        XCTAssertEqual(secItem.kind, .secret)
        XCTAssertEqual(secItem.secret?.requestKind, .login)
        XCTAssertEqual(secMeta.secretRequestKind, .login)

        // 8. Direct delegation proof: injected WireInboxItemProjection drives canonical fields.
        let injected = WireInboxItemProjection(
            id: "rust-id-99",
            threadID: "rust-thr-99",
            requestID: "rust-req-99",
            kind: "handoff",
            isLiveAnswerable: false,
            shouldOpenThreadInstead: true,
            supportsAcceptAlways: false,
            allowCustomAnswer: false,
            handoffTargetKind: "browser",
            summary: "Projected by Rust FFI"
        )
        let (delegated, delegatedMeta) = try XCTUnwrap(
            frames.parseDecisionItem(
                ["id": "ignored-raw-id", "status": "open"],
                environmentID: "env-1",
                envName: "Studio",
                nowMs: nowMs,
                preProjected: injected
            )
        )
        XCTAssertEqual(delegated.id, "rust-id-99")
        XCTAssertEqual(delegated.kind, .handoff)
        XCTAssertEqual(delegated.handoff?.target, .browser)
        XCTAssertFalse(delegated.canOperate)
        XCTAssertEqual(delegated.title, "Projected by Rust FFI")
        XCTAssertEqual(delegatedMeta.threadID, "rust-thr-99")
        XCTAssertEqual(delegatedMeta.requestID, "rust-req-99")
    }

    func testInboxUnlistedApprovalsAndRoutedToParentBadgeAccounting() {
        let personItem = InboxDecisionItem(
            id: "i1", threadID: "env::t1", kind: .approval, title: "A", summary: "A",
            requiresBiometricApproval: false, machineID: "env", routedToParent: false
        )
        let parentItem = InboxDecisionItem(
            id: "i2", threadID: "env::t2", kind: .approval, title: "B", summary: "B",
            requiresBiometricApproval: false, machineID: "env", routedToParent: true
        )

        XCTAssertEqual(inboxQueueWaitingCount(items: [personItem, parentItem], unlistedApprovals: 0), 1)
        XCTAssertEqual(inboxQueueWaitingCount(items: [personItem, parentItem], unlistedApprovals: 3), 4)
        XCTAssertEqual(inboxQueueWaitingCount(items: [parentItem], unlistedApprovals: -2), 0)
        XCTAssertEqual(inboxCountLine(isPartial: false, queueCount: 1, waitingCount: 0, unlistedApprovals: 2), "2 need you")
        XCTAssertEqual(inboxCountLine(isPartial: false, queueCount: 1, waitingCount: 0, unlistedApprovals: 0), "1 with agents")
    }
}

/// Offline-only test double reading directly from a given `GoatArtifactRustStore` instance.
private final class SendableCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() -> Int {
        lock.withLock {
            count += 1
            return count
        }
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
