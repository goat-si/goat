import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression & contract parity suite for iOS Build 20 FFI Wire Lane 1:
/// - Seq 920 P0: Foreground Home Hub auto-reconnect stall after host restart (0/N -> automatic recovery,
///   stale Pen path/tunnel purge on backoff, wedged pending-dial eviction, zero-CPU disarm when online)
/// - R-18A: Core Store SQLite v3 (`query_root_cards_page`, `shell_summary_counts`, `hydrate_card_indexes`,
///   unbounded SQLite cursor KV > 512 KiB, auto-GSB1 `open_managed_socket_with_options` + `send_text` + `managed_socket_info`)
/// - R-17D: `SupervisorHandle` cross-host Hub failover, failback probe slot gating, & `fold_machine_interest` / `fold_interest_levels`
final class Build20FfiWire1CoreSupervisorTests: XCTestCase {
    // MARK: - Test Double Covering R-18A + R-17D + Roaming

    private final class Wire1SpyBridge:
        NativeClientBridgeProtocol,
        PenRoamingBridgeProtocol,
        NativeCardSyncCursorBridge,
        NativeShellStoreR18ABridge,
        NativeSupervisorBridgeProtocol,
        @unchecked Sendable
    {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _openedSocketIDs: [String] = []
        private var _openedEnvIDs: [String] = []
        private var _canceledOpens: [(socketID: String, generation: UInt64)] = []
        private var _forgetPathsCount = 0
        private var _retireTunnelsCount = 0
        private var _noteNetworkChangedCount = 0
        private var _autoConnectFromAttempt: Int = Int.max
        private var _cursorsByEnv: [String: String] = [:]
        private var _setCursorCalls: [(env: String, bytes: Int)] = []
        private var _clearCursorCalls: [String] = []
        private var _hydratedCount: UInt64 = 42
        private var _v3Summary = NativeShellSummaryRecord(
            totalCards: 120, archivedCards: 10, totalRunning: 3, totalNeedsYou: 2,
            machines: [NativeShellMachineCountRecord(machineID: "env-hub-1", totalCards: 120, archivedCards: 10, runningCards: 3, needsYouCards: 2, latestUpdatedAtMs: 1_700_000_000_000, rootCards: 95)],
            totalRoots: 95
        )
        private var _managedSocketInfoByID: [String: NativeManagedSocketInfo] = [:]
        private var _v3PayloadsByEnv: [String: [(card: NativeShellCardRecord, rawJSON: String)]] = [:]

        // R-17D supervisor state double
        private var _syncedCatalogHosts: [NativeSupervisorHostSpec] = []
        private var _failoverConfig: NativeHubFailoverConfig?
        private var _failoverState = NativeHubFailoverState()
        private var _standbyPromotionMap: [String: String] = [:]
        private var _healthReports: [(env: String, health: NativeHubHealth)] = []
        private var _failbackProbeAllowedHistory: [Bool] = []
        private var _resetFailuresCount = 0
        private var _lifecyclePhases: [NativeSupervisorLifecyclePhase] = []
        private var _networkPathChangedCount = 0
        private var _backgroundQuiesceCount = 0
        private var _revokedHosts: [String] = []
        private var _lastFoldInput: NativeMachineInterestInput?
        private var _nextDeadlineOffsetMs: UInt64? = 15_000
        private var _openWaiters: [(targetCount: Int, cont: CheckedContinuation<Void, Never>)] = []

        var openedSocketIDs: [String] { lock.withLock { _openedSocketIDs } }
        var openedEnvIDs: [String] { lock.withLock { _openedEnvIDs } }
        var canceledOpens: [(socketID: String, generation: UInt64)] { lock.withLock { _canceledOpens } }
        var forgetPathsCount: Int { lock.withLock { _forgetPathsCount } }
        var retireTunnelsCount: Int { lock.withLock { _retireTunnelsCount } }
        var noteNetworkChangedCount: Int { lock.withLock { _noteNetworkChangedCount } }
        var setCursorCalls: [(env: String, bytes: Int)] { lock.withLock { _setCursorCalls } }
        var clearCursorCalls: [String] { lock.withLock { _clearCursorCalls } }
        var syncedCatalogHosts: [NativeSupervisorHostSpec] { lock.withLock { _syncedCatalogHosts } }
        var healthReports: [(env: String, health: NativeHubHealth)] { lock.withLock { _healthReports } }
        var failbackProbeAllowedHistory: [Bool] { lock.withLock { _failbackProbeAllowedHistory } }
        var resetFailuresCount: Int { lock.withLock { _resetFailuresCount } }
        var lifecyclePhases: [NativeSupervisorLifecyclePhase] { lock.withLock { _lifecyclePhases } }
        var networkPathChangedCount: Int { lock.withLock { _networkPathChangedCount } }
        var backgroundQuiesceCount: Int { lock.withLock { _backgroundQuiesceCount } }
        var revokedHosts: [String] { lock.withLock { _revokedHosts } }
        var lastFoldInput: NativeMachineInterestInput? { lock.withLock { _lastFoldInput } }
        var failoverConfig: NativeHubFailoverConfig? { lock.withLock { _failoverConfig } }

        func setAutoConnectFromAttempt(_ attempt: Int) { lock.withLock { _autoConnectFromAttempt = attempt } }
        func setNextDeadlineOffsetMs(_ ms: UInt64?) { lock.withLock { _nextDeadlineOffsetMs = ms } }
        func seedV3Card(environmentID: String, threadID: String, title: String) {
            let rec = NativeShellCardRecord(
                environmentID: environmentID, threadID: threadID, title: title, projectName: "goat",
                previewText: "ok", status: "idle", running: false, needsYou: false, archived: false,
                pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1_700_000_000_000
            )
            let raw = #"{"id":"\#(threadID)","title":"\#(title)","status":"idle","updatedAt":"2026-12-21T00:00:00Z","machine":{"nodeId":"\#(environmentID)","name":"\#(environmentID)"}}"#
            lock.withLock { _v3PayloadsByEnv[environmentID, default: []].append((rec, raw)) }
        }
        func clearV3Cards() { lock.withLock { _v3PayloadsByEnv.removeAll() } }
        func configureAutoFailover(from primary: String, to standby: String) {
            lock.withLock { _standbyPromotionMap[primary] = standby }
        }
        func setPersistedCursor(_ cursor: String, for env: String) { lock.withLock { _cursorsByEnv[env] = cursor } }
        func setManagedSocketInfo(_ info: NativeManagedSocketInfo) { lock.withLock { _managedSocketInfoByID[info.socketID] = info } }

        func waitForOpenedCount(_ target: Int) async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let ready = lock.withLock { () -> Bool in
                    if _openedSocketIDs.count >= target { return true }
                    _openWaiters.append((target, cont))
                    return false
                }
                if ready { cont.resume() }
            }
        }

        // MARK: PenRoamingBridgeProtocol
        func penForgetPaths() { lock.withLock { _forgetPathsCount += 1 } }
        @discardableResult func penRetireTunnels() -> UInt32 { lock.withLock { _retireTunnelsCount += 1; return 1 } }
        func noteDirectHintNetworkChanged() { lock.withLock { _noteNetworkChangedCount += 1 } }
        @discardableResult func cancelPendingSocketOpen(socketID: String, generation: UInt64) -> Bool {
            lock.withLock { _canceledOpens.append((socketID, generation)) }
            return true
        }
        func isSocketOnRelay(socketID: String) -> Bool {
            lock.withLock { _managedSocketInfoByID[socketID]?.isRelay ?? false }
        }

        // MARK: NativeCardSyncCursorBridge (R-18A Unbounded SQLite Cursor KV)
        func getCardSyncCursor(environmentID: String) throws -> String? { lock.withLock { _cursorsByEnv[environmentID] } }
        func setCardSyncCursor(environmentID: String, cursor: String) throws {
            lock.withLock { _cursorsByEnv[environmentID] = cursor; _setCursorCalls.append((environmentID, cursor.utf8.count)) }
        }
        func clearCardSyncCursor(environmentID: String) throws {
            lock.withLock { _cursorsByEnv.removeValue(forKey: environmentID); _clearCursorCalls.append(environmentID) }
        }

        // MARK: NativeShellStoreR18ABridge (R-18A SQLite v3 Core Store)
        func queryRootCardsPageV3(_ query: NativeRootCardsPageQuery) throws -> NativeShellCardsPageV3 {
            let seededAll: [(card: NativeShellCardRecord, rawJSON: String)] = lock.withLock {
                if let env = query.environmentID { return _v3PayloadsByEnv[env] ?? [] }
                return _v3PayloadsByEnv.values.flatMap { $0 }
            }
            if !seededAll.isEmpty {
                let slice = Array(seededAll.prefix(Int(query.limit)))
                return NativeShellCardsPageV3(
                    cards: slice.map(\.card),
                    rawPayloadJSONs: slice.map(\.rawJSON),
                    nextCursor: nil,
                    hasMore: false
                )
            }
            let cards = try inner.queryShellCards(environmentID: query.environmentID, limit: query.limit)
            let filtered = query.rootOnly == true ? cards.filter { !$0.archived && $0.isTopLevelRoot } : cards
            return NativeShellCardsPageV3(cards: Array(filtered.prefix(Int(query.limit))), rawPayloadJSONs: [], nextCursor: nil, hasMore: false)
        }
        func shellSummaryV3() throws -> NativeShellSummaryRecord { lock.withLock { _v3Summary } }
        func hydrateCardIndexes() throws -> UInt64 { lock.withLock { _hydratedCount } }
        func managedSocketInfo(socketID: String) throws -> NativeManagedSocketInfo? { lock.withLock { _managedSocketInfoByID[socketID] } }

        // MARK: NativeSupervisorBridgeProtocol (R-17D Hub Failover & Interest Folding)
        func syncSupervisorCatalog(_ hosts: [NativeSupervisorHostSpec]) throws { lock.withLock { _syncedCatalogHosts = hosts } }
        func configureHubFailover(_ config: NativeHubFailoverConfig) throws { lock.withLock { _failoverConfig = config } }
        func setPreferredHub(_ preferredHubID: String?, nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock {
                _failoverState = NativeHubFailoverState(preferredHubID: preferredHubID, activeHubID: preferredHubID, failedOver: false, standbyCandidates: _failoverState.standbyCandidates)
                return _failoverState
            }
        }
        func setHubFailoverCandidates(preferredHubID: String?, candidates: [NativeHubCandidate], nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock {
                let ids = candidates.map(\.environmentID)
                let pref = preferredHubID ?? ids.first
                let standbys = ids.filter { $0 != pref }
                _failoverState = NativeHubFailoverState(preferredHubID: pref, activeHubID: _failoverState.failedOver ? _failoverState.activeHubID : pref, failedOver: _failoverState.failedOver, failoverReason: _failoverState.failoverReason, standbyCandidates: standbys, failbackProbeID: _failoverState.failbackProbeID)
                return _failoverState
            }
        }
        func promoteStandbyHub(environmentID: String, nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock {
                _failoverState = NativeHubFailoverState(preferredHubID: environmentID, activeHubID: environmentID, failedOver: false, standbyCandidates: _failoverState.standbyCandidates.filter { $0 != environmentID })
                return _failoverState
            }
        }
        func reportHubHealth(environmentID: String, health: NativeHubHealth, nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock {
                _healthReports.append((environmentID, health))
                if health == .down, let standby = _standbyPromotionMap[environmentID] {
                    _failoverState = NativeHubFailoverState(
                        preferredHubID: environmentID, activeHubID: standby, failedOver: true,
                        failoverReason: .preferredUnreachable, standbyCandidates: [standby], failbackProbeID: environmentID
                    )
                } else if health == .healthy, _failoverState.failedOver, environmentID == _failoverState.preferredHubID {
                    _failoverState = NativeHubFailoverState(
                        preferredHubID: environmentID, activeHubID: environmentID, failedOver: false,
                        failoverReason: nil, standbyCandidates: _failoverState.standbyCandidates, failbackProbeID: nil
                    )
                }
                return _failoverState
            }
        }
        func resetHubFailoverFailures(nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock { _resetFailuresCount += 1; return _failoverState }
        }
        func setHubFailbackProbeAllowed(_ allowed: Bool, nowMs: UInt64) throws -> NativeHubFailoverState {
            lock.withLock {
                _failbackProbeAllowedHistory.append(allowed)
                _failoverState = NativeHubFailoverState(
                    preferredHubID: _failoverState.preferredHubID, activeHubID: _failoverState.activeHubID,
                    failedOver: _failoverState.failedOver, failoverReason: _failoverState.failoverReason,
                    standbyCandidates: _failoverState.standbyCandidates,
                    failbackProbeID: (allowed && _failoverState.failedOver) ? _failoverState.preferredHubID : nil
                )
                return _failoverState
            }
        }
        func hubFailoverState() throws -> NativeHubFailoverState { lock.withLock { _failoverState } }
        func hubFailoverNextDeadlineMs(nowMs: UInt64) throws -> UInt64? {
            lock.withLock {
                guard _failoverState.failedOver, let offset = _nextDeadlineOffsetMs else { return nil }
                return nowMs + offset
            }
        }
        func hubFailoverWatchedIDs() throws -> [String] {
            lock.withLock {
                [_failoverState.activeHubID, _failoverState.failedOver ? _failoverState.preferredHubID : nil]
                    .compactMap { $0 }
            }
        }
        func foldMachineInterest(_ input: NativeMachineInterestInput, nowMs: UInt64) throws -> NativeFoldedMachineInterestPlan {
            lock.withLock {
                _lastFoldInput = input
                let home = _failoverState.activeHubID
                let direct = input.clearDirectPeer ? nil : (input.explicitPeerID ?? (input.explicitPeersOnly ? nil : input.routeEnvironmentID))
                let effectiveDirect = (direct != home) ? direct : nil
                var targets: [NativeSocketTarget] = []
                if let home { targets.append(NativeSocketTarget(environmentID: home, isHome: true, reason: _failoverState.failedOver ? .failoverStandby : .homeHub)) }
                if let effectiveDirect { targets.append(NativeSocketTarget(environmentID: effectiveDirect, isHome: false, reason: .focusedPeer)) }
                var interests: [NativeFoldedMachineInterest] = []
                for env in Set(input.visibleEnvironmentIDs + [home, effectiveDirect].compactMap { $0 }).sorted() {
                    let level: NativeMachineInterestLevel = input.hidden ? .summary : (env == effectiveDirect || env == input.routeEnvironmentID ? .focus : .visible)
                    interests.append(NativeFoldedMachineInterest(environmentID: env, level: level, openMachine: env == effectiveDirect))
                }
                return NativeFoldedMachineInterestPlan(
                    maxActiveSockets: 2, homeHubID: home, directPeerID: effectiveDirect,
                    failbackProbeID: effectiveDirect == nil ? _failoverState.failbackProbeID : nil,
                    activeTargets: targets, evictEnvironmentIDs: [], machineInterests: interests,
                    hubFailover: _failoverState
                )
            }
        }
        func foldInterestLevels(_ levels: [NativeMachineInterestLevel], hidden: Bool) throws -> NativeMachineInterestLevel {
            hidden ? .summary : (levels.max() ?? .summary)
        }
        func syncSupervisorLifecyclePhase(_ phase: NativeSupervisorLifecyclePhase, nowMs: UInt64) { lock.withLock { _lifecyclePhases.append(phase) } }
        func syncSupervisorNetworkPathChanged(nowMs: UInt64) { lock.withLock { _networkPathChangedCount += 1 } }
        func syncSupervisorBackgroundQuiesce(nowMs: UInt64) { lock.withLock { _backgroundQuiesceCount += 1 } }
        func syncSupervisorRevokeHost(_ environmentID: String) { lock.withLock { _revokedHosts.append(environmentID) } }

        // MARK: NativeClientBridgeProtocol
        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            let (attempt, readyWaiters) = lock.withLock { () -> (Int, [CheckedContinuation<Void, Never>]) in
                _openedSocketIDs.append(request.socketID)
                _openedEnvIDs.append(environmentID)
                let count = _openedSocketIDs.count
                var ready: [CheckedContinuation<Void, Never>] = []
                _openWaiters.removeAll { entry in
                    if count >= entry.targetCount { ready.append(entry.cont); return true }
                    return false
                }
                return (count, ready)
            }
            try inner.openManagedSocket(environmentID: environmentID, request: request)
            if lock.withLock({ attempt >= _autoConnectFromAttempt }) {
                inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
                    environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil
                )], hasMore: false))
            }
            readyWaiters.forEach { $0.resume() }
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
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
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { lock.withLock { _v3Summary } }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) { inner.setSocketCloseDetailHandler(handler) }
    }

    private func makeClient(
        bridge: any NativeClientBridgeProtocol,
        machineIDs: [String] = ["env-hub-1"],
        reconnectBase: TimeInterval = 0.02,
        reconnectMax: TimeInterval = 0.06,
        cursorStore: LiveCardCursorStore? = nil
    ) -> LiveGoatCoreClient {
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests.b20ffi1.\(UUID().uuidString)",
            displayName: "GOAT B20 FFI1",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests.b20ffi1",
            appGroupIdentifier: "group.si.goat.tests.b20ffi1",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        store.savePairedMachines(machineIDs.enumerated().map { idx, envID in
            PersistedPairedMachineRecord(
                environmentID: envID,
                nodeID: envID,
                displayName: idx == 0 ? "Home Mac" : "Standby \(idx)",
                remoteNoisePubB64: Data(repeating: UInt8(0x30 + idx), count: 32).base64EncodedString(),
                relays: ["https://relay.goat.si"],
                direct: ["127.0.0.1:9443"],
                hostAddress: "127.0.0.1:9443",
                routeKindRaw: ConnectionRouteKind.directLAN.rawValue
            )
        })
        return LiveGoatCoreClient(
            bridge: bridge,
            identity: identity,
            machineStore: store,
            reconnectBaseDelaySeconds: reconnectBase,
            reconnectMaxDelaySeconds: reconnectMax,
            enableNetworkMonitor: false,
            hotShellStore: NativeHotShellSnapshotStore(fileURL: nil),
            cardCursorStore: cursorStore
        )
    }

    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    // MARK: - Seq 920 P0: Foreground Stalled Reconnect Recovery After Host Restart

    func testSeq920P0_ForegroundHostRestartBackoffPurgesStalePenPathsAndRecovers() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1"])
        _ = try await client.loadWorkspaceSnapshot()
        let initialSock = try XCTUnwrap(bridge.openedSocketIDs.first)

        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: initialSock, state: "connected", detail: nil)], hasMore: false))
        await client.waitForDrainIdle()
        let onlineBefore = try await client.loadWorkspaceSnapshot().machines.filter { $0.status == .online }.count
        XCTAssertEqual(onlineBefore, 1)

        bridge.setAutoConnectFromAttempt(3)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: initialSock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()

        await bridge.waitForOpenedCount(2)
        XCTAssertGreaterThanOrEqual(bridge.openedSocketIDs.count, 2)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: bridge.openedSocketIDs[1], state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()

        await bridge.waitForOpenedCount(3)
        await client.waitForDrainIdle()
        let onlineAfter = try await client.loadWorkspaceSnapshot().machines.filter { $0.status == .online }.count
        XCTAssertEqual(onlineAfter, 1)
        XCTAssertGreaterThan(bridge.forgetPathsCount, 0)
        XCTAssertGreaterThan(bridge.retireTunnelsCount, 0)
        XCTAssertFalse(client.hasActiveForegroundWatchdogForTesting, "Watchdog must disarm when connected (0% idle CPU)")
    }

    func testSeq920P0_ForegroundWatchdogEvictsWedgedPendingDialRecoversAndDisarmsOnConnectOrBackground() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        // Fast initial backoff lets retry #2 start quickly and wedge forever in pendingSocketIDByEnv (no onOpen/onClose).
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1"], reconnectBase: 0.02, reconnectMax: 0.04)
        client.setForegroundWatchdogIntervalsForTesting(interval: 0.04, pendingDialTimeout: 0.05)

        // Initial dial connects cleanly, then host restarts and retry #2 wedges forever in pendingSocketIDByEnv.
        _ = try await client.loadWorkspaceSnapshot()
        let firstSock = try XCTUnwrap(bridge.openedSocketIDs.first)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: firstSock, state: "connected", detail: nil)], hasMore: false))
        await client.waitForDrainIdle()
        XCTAssertFalse(client.hasActiveForegroundWatchdogForTesting)

        // Disconnect triggers 0/1 online -> backoff starts #2 (wedges) -> watchdog cancels #2, purges Pen paths, dials #3 which connects!
        bridge.setAutoConnectFromAttempt(3)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: firstSock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()

        await bridge.waitForOpenedCount(3)
        await client.waitForDrainIdle()
        let recoveredOnline = try await client.loadWorkspaceSnapshot().machines.filter { $0.status == .online }.count
        XCTAssertEqual(recoveredOnline, 1, "Watchdog must recover from wedged pending dial without app relaunch")
        XCTAssertFalse(bridge.canceledOpens.isEmpty, "Watchdog must cancel wedged pending dial")
        XCTAssertGreaterThan(bridge.forgetPathsCount, 0)
        XCTAssertGreaterThan(bridge.retireTunnelsCount, 0)
        XCTAssertFalse(client.hasActiveForegroundWatchdogForTesting, "Watchdog must disarm once online")

        // Backgrounding while 0/1 online must cancel watchdog and suppress all reconnect timers.
        bridge.setAutoConnectFromAttempt(99)
        let activeSock = try XCTUnwrap(bridge.openedSocketIDs.last)
        client.handleSceneDidEnterBackground()
        XCTAssertTrue(bridge.lifecyclePhases.contains(.background))
        XCTAssertGreaterThan(bridge.backgroundQuiesceCount, 0)
        let opensWhenBackgrounded = bridge.openedSocketIDs.count
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: activeSock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()
        XCTAssertFalse(client.hasActiveForegroundWatchdogForTesting, "Watchdog must NOT arm while backgrounded")
        XCTAssertFalse(client.hasPendingReconnectTimerForTesting, "Backoff timer must NOT arm while backgrounded")
        XCTAssertEqual(bridge.openedSocketIDs.count, opensWhenBackgrounded, "Zero dials while backgrounded")
    }

    func testCGateR1_P1_3_WatchdogRespectsHealthyExponentialBackoffWithoutClobbering() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1"], reconnectBase: 5.0, reconnectMax: 10.0)
        client.setForegroundWatchdogIntervalsForTesting(interval: 0.03, pendingDialTimeout: 0.05)

        _ = try await client.loadWorkspaceSnapshot()
        let firstSock = try XCTUnwrap(bridge.openedSocketIDs.first)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: firstSock, state: "connected", detail: nil)], hasMore: false))
        await client.waitForDrainIdle()

        // Disconnect schedules a healthy 5.0s backoff timer (no wedged pending dial).
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: firstSock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting)
        XCTAssertTrue(client.hasActiveForegroundWatchdogForTesting)

        // Let >3 watchdog intervals elapse via DispatchQueue expectation (no Task.sleep).
        let exp = expectation(description: "watchdog ticks pass without clobbering backoff")
        DispatchQueue.global(qos: .userInitiated).asyncAfter(deadline: .now() + 0.12) { exp.fulfill() }
        await fulfillment(of: [exp], timeout: 2.0)

        XCTAssertEqual(bridge.openedSocketIDs.count, 1, "Watchdog must NOT defeat healthy exponential backoff")
        XCTAssertEqual(bridge.retireTunnelsCount, 0, "Watchdog must NOT spam penRetireTunnels while healthy backoff timer is pending")
        XCTAssertEqual(bridge.resetFailuresCount, 0, "Watchdog must NOT reset failover failures on every tick")
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting, "Healthy backoff timer must remain intact")
    }

    // MARK: - R-18A Unbounded SQLite Cursor KV (> 512 KiB) & Core Store Contracts

    func testR18A_UnboundedSQLiteCursorKVPersistsOver512KiBAndResumesColdStartAndClearsOn4401() async throws {
        let bridge = Wire1SpyBridge()
        let cursorStore = LiveCardCursorStore.inMemory(rustCursorBridge: bridge)
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1"], cursorStore: cursorStore)

        // Build a > 600 KiB multi-host cursor (exceeding legacy 512 KiB flat-file cap!).
        let bigRemotes: [[String: Any]] = (0..<2_500).map { i in
            ["nodeId": "peer-\(String(format: "%04d", i))", "epoch": "ep-\(i)-\(String(repeating: "x", count: 180))", "cardSeq": i + 1]
        }
        let persisted = cursorStore.recordCaughtUp(
            environmentID: "env-hub-1",
            cursorObject: ["epoch": "hub-ep-1", "cardSeq": 9_630, "remotes": bigRemotes],
            isDelta: false,
            rawCardsForAtomicBaseline: nil
        )
        let cursorJSON = try XCTUnwrap(persisted)
        XCTAssertGreaterThan(cursorJSON.utf8.count, LiveCardCursorStore.maxBaselineBytes, "Test cursor must exceed legacy 512 KiB cap")
        XCTAssertEqual(bridge.setCursorCalls.last?.env, "env-hub-1")
        XCTAssertEqual(bridge.setCursorCalls.last?.bytes, cursorJSON.utf8.count)

        // Simulate cold start with EMPTY SQLite v3 -> MUST return nil so previously synced threads never vanish (C-Gate R1 P0 #1)!
        let emptyColdStore = LiveCardCursorStore.inMemory(rustCursorBridge: bridge)
        let emptyColdClient = makeClient(bridge: bridge, machineIDs: ["env-hub-1"], cursorStore: emptyColdStore)
        XCTAssertNil(emptyColdClient.resolvedColdStartCardsCursor(for: "env-hub-1"), "Must NOT send cursor when SQLite v3 cannot losslessly hydrate frames.cardsByEnv")

        // Now seed SQLite v3 card payloads for env-hub-1 -> cold start losslessly hydrates frames.cardsByEnv AND resumes > 512 KiB cursor!
        bridge.seedV3Card(environmentID: "env-hub-1", threadID: "thr-hydrated-1", title: "Restored Thread")
        let coldCursorStore = LiveCardCursorStore.inMemory(rustCursorBridge: bridge)
        let coldClient = makeClient(bridge: bridge, machineIDs: ["env-hub-1"], cursorStore: coldCursorStore)
        let resumed = coldClient.resolvedColdStartCardsCursor(for: "env-hub-1")
        XCTAssertEqual(resumed, cursorJSON, "Cold start must resume > 512 KiB cursor after lossless SQLite v3 hydration")
        XCTAssertTrue(coldClient.frames.hasLiveCards(environmentID: "env-hub-1"), "frames.cardsByEnv must be populated before sending delta cursor")

        // removeRemote updates Rust SQLite KV cleanly.
        let afterRemove = coldCursorStore.removeRemote(environmentID: "env-hub-1", remoteNodeID: "peer-0000")
        XCTAssertNotNil(afterRemove)
        XCTAssertFalse(afterRemove!.contains("\"peer-0000\""))
        XCTAssertEqual(bridge.setCursorCalls.count, 2)

        // 4401 revoke clears Rust SQLite KV cleanly.
        coldCursorStore.clear(environmentID: "env-hub-1")
        XCTAssertEqual(bridge.clearCursorCalls, ["env-hub-1"])
        XCTAssertNil(coldCursorStore.cursor(for: "env-hub-1"))
        _ = client
    }

    func testCGateR1_P1AndP2_RevokedHubExcludedCatalogSyncedFailbackProbeDialedAndZstdPrefixMatched() async throws {
        // P2 #6: Both legacy "transport-zstd-*" and R-18A Rust "zstd-*" declined error frames route to .transportControl.
        let rustDecline = UniFFINativeClientBridge.InboundFrameLaneClassifier.classifyEnvelope(
            rawJSON: #"{"type":"error","reqId":"zstd-1-42","code":"unsupported"}"#
        )
        XCTAssertEqual(rustDecline.lane, .transportControl)
        let legacyDecline = UniFFINativeClientBridge.InboundFrameLaneClassifier.classifyEnvelope(
            rawJSON: #"{"type":"error","reqId":"transport-zstd-sock1-1","code":"unsupported"}"#
        )
        XCTAssertEqual(legacyDecline.lane, .transportControl)

        // P1 #3 + P1 #4: Catalog sync (`applyCatalogSnapshot`), preferredHub anchoring, 4401 revoked hub exclusion, and failback probe dial.
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        bridge.configureAutoFailover(from: "env-hub-1", to: "env-standby-2")
        bridge.setNextDeadlineOffsetMs(20)
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1", "env-standby-2"], reconnectBase: 5.0, reconnectMax: 10.0)

        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridge.syncedCatalogHosts.map(\.environmentID), ["env-hub-1", "env-standby-2"], "Must sync paired hosts via applyCatalogSnapshot")
        let primarySock = try XCTUnwrap(bridge.openedSocketIDs.first)

        // Disconnect primary -> fails over to standby-2, sets activeMachineID = env-standby-2, AND preserves preferredHubID = env-hub-1!
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: primarySock, state: "connected", detail: nil)], hasMore: false))
        await client.waitForDrainIdle()
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: primarySock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()
        XCTAssertEqual(client.socketGovernor.currentHomeEnvironmentID, "env-standby-2")
        client.syncHubFailoverCatalog()
        XCTAssertEqual(client.socketGovernor.hubFailoverState().preferredHubID, "env-hub-1", "Standby promotion must NOT clobber preferredHubID")

        // Failover deadline timer dials failbackProbeID ("env-hub-1") on free Socket #2!
        await bridge.waitForOpenedCount(3)
        XCTAssertEqual(bridge.openedEnvIDs.last, "env-hub-1", "Failover deadline timer must dial preferredHub failback probe")

        // 4401 revoke on env-standby-2 excludes it from governedHomeMachineForAutoConnect.
        bridge.setNextDeadlineOffsetMs(nil)
        let standbySock = bridge.openedSocketIDs[1]
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-standby-2", socketID: standbySock, state: "disconnected", detail: "closeCode=4401 refusalReason=unlisted")], hasMore: false))
        await client.waitForDrainIdle()
        XCTAssertTrue(bridge.revokedHosts.contains("env-standby-2"))
        let autoHome = client.governedHomeMachineForAutoConnect()
        XCTAssertFalse(autoHome.contains(where: { $0.environmentID == "env-standby-2" }), "4401-revoked hub must be excluded from auto-connect")
    }

    // MARK: - Build 28 (audit P0-1): a computer that was just paired stays the active one

    private func pair(_ id: String, _ client: LiveGoatCoreClient, _ bridge: Wire1SpyBridge) async throws {
        bridge.inner.pairHttpResponder = { _, _, _ in
            PenPairingHttpResponse(status: 200, bodyText: LiveGoatCoreClientProjections.encodeJSON(["environmentId": id, "label": "New Mac"]))
        }
        let relay = Array("https://158-180-76-7.sslip.io".utf8)
        var link: [UInt8] = [2] + Array(repeating: 0x11, count: 16) + Array(repeating: 0x22, count: 32) + Array(repeating: 0x33, count: 32)
        withUnsafeBytes(of: UInt32(1_900_000_000).bigEndian) { link.append(contentsOf: $0) }
        link += [1, UInt8(relay.count)] + relay + [1, 4, 100, 64, 1, 9, 0xB7, 0xAD]
        let text = Data(link).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
        let machine = try await client.pairMachine(input: .qrPayload("goat2://pair?pen=\(text)"))
        XCTAssertEqual(machine.id, id)
        await report("connected", id, client, bridge)
    }

    private func report(_ state: String, _ id: String, _ client: LiveGoatCoreClient, _ bridge: Wire1SpyBridge) async {
        guard let index = bridge.openedEnvIDs.lastIndex(of: id) else { return XCTFail("\(id) was never dialed") }
        let change = NativeClientChange.socketStateChanged(
            environmentID: id, socketID: bridge.openedSocketIDs[index], state: state, detail: state == "connected" ? nil : "closeCode=1006"
        )
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [change], hasMore: false))
        await client.waitForDrainIdle()
    }

    private func assertActive(_ id: String, _ client: LiveGoatCoreClient, _ what: String, line: UInt = #line) async throws {
        let snapshot = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snapshot.activeMachine?.id, id, what, line: line)
        XCTAssertEqual(client.socketGovernor.currentHomeEnvironmentID, id, what, line: line)
        XCTAssertEqual(client.socketGovernor.hubFailoverState().activeHubID, id, what, line: line)
    }

    func testPairingANewComputerWhileTheOldOneIsDeadKeepsTheNewOneActive() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        let client = makeClient(bridge: bridge, machineIDs: ["env-old"], reconnectBase: 5, reconnectMax: 10)
        _ = try await client.loadWorkspaceSnapshot()
        try await pair("env-new", client, bridge)
        try await assertActive("env-new", client, "the old computer never answered")
    }

    func testPairingANewComputerDuringAFailoverKeepsTheNewOneActive() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        bridge.configureAutoFailover(from: "env-old", to: "env-standby")
        bridge.setNextDeadlineOffsetMs(nil)
        let client = makeClient(bridge: bridge, machineIDs: ["env-old", "env-standby"], reconnectBase: 5, reconnectMax: 10)
        _ = try await client.loadWorkspaceSnapshot()
        await report("connected", "env-old", client, bridge)
        await report("disconnected", "env-old", client, bridge)
        try await assertActive("env-standby", client, "control: the standby took over")
        try await pair("env-new", client, bridge)
        try await assertActive("env-new", client, "neither the old computer nor its standby comes back")
        client.syncHubFailoverCatalog()
        XCTAssertEqual(client.socketGovernor.hubFailoverState().preferredHubID, "env-new")
    }

    func testR18A_BridgeSourceContractsAndSQLiteV3AndAutoGSB1() throws {
        // Unattached UniFFINativeClientBridge must throw honestly (never swallow errors).
        XCTAssertThrowsError(try UniFFINativeClientBridge(conversationsDBPath: "/tmp/unused.sqlite"))

        let bridgeSrc = try String(contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge.swift"), encoding: .utf8)
        let socketsSrc = try String(contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge+SocketsAndPairing.swift"), encoding: .utf8)
        let supSrc = try String(contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFISupervisorBridge.swift"), encoding: .utf8)

        // R-18A canonical exports wired
        XCTAssertTrue(bridgeSrc.contains("config.includeSchemaBinary = includeSchemaBinary"))
        XCTAssertTrue(bridgeSrc.contains("handle.shellSummaryCounts()"))
        XCTAssertTrue(bridgeSrc.contains("handle.queryRootCardsPage(query:"))
        XCTAssertTrue(bridgeSrc.contains("handle.cardIndexes()"))
        XCTAssertFalse(bridgeSrc.contains("let maxPages = 64"), "Legacy 64-page cursor loop must be deleted")

        XCTAssertTrue(socketsSrc.contains("handle.openManagedSocketWithOptions("))
        XCTAssertTrue(socketsSrc.contains("defaultManagedSocketOptions()"))
        XCTAssertTrue(socketsSrc.contains("ManagedSocketListener"))
        XCTAssertTrue(socketsSrc.contains("handle.sendText(socketId:"))
        XCTAssertTrue(socketsSrc.contains("handle.managedSocketInfo(socketId:"))
        XCTAssertFalse(socketsSrc.contains(": PenSocketListener"), "Legacy custom PenSocketListener must be replaced by R-18A ManagedSocketListener")

        XCTAssertTrue(supSrc.contains("handle.getCardSyncCursor("))
        XCTAssertTrue(supSrc.contains("handle.setCardSyncCursor("))
        XCTAssertTrue(supSrc.contains("handle.clearCardSyncCursor("))
        XCTAssertTrue(supSrc.contains("handle.hydrateCardIndexes()"))

        // R-17D all 12 SupervisorHandle exports wired
        for marker in [
            "configureHubFailover(", "setPreferredHub(", "setHubFailoverCandidates(",
            "promoteStandbyHub(", "reportHubHealth(", "resetHubFailoverFailures(",
            "setHubFailbackProbeAllowed(", "hubFailoverState()", "hubFailoverNextDeadlineMs(",
            "hubFailoverWatchedIds()", "foldMachineInterest(", "foldInterestLevels(",
        ] {
            XCTAssertTrue(supSrc.contains(marker), "UniFFISupervisorBridge.swift must wire R-17D export \(marker)")
        }

        // Exercise R-18A shell store spy contract
        let spy = Wire1SpyBridge()
        XCTAssertEqual(try spy.hydrateCardIndexes(), 42)
        XCTAssertEqual(try spy.shellSummaryV3().totalRoots, 95)
        XCTAssertEqual(try spy.shellSummaryV3().machines.first?.rootCards, 95)
        spy.setManagedSocketInfo(NativeManagedSocketInfo(
            environmentID: "env-hub-1", socketID: "sock-1", generation: 1, attachmentEpoch: 1,
            connected: true, isRelay: true, isDirect: false, closeCode: nil, closeReason: nil,
            clean: nil, refusalReason: nil, error: nil, includeSchemaBinary: true
        ))
        let info = try XCTUnwrap(try spy.managedSocketInfo(socketID: "sock-1"))
        XCTAssertTrue(info.includeSchemaBinary)
        XCTAssertTrue(spy.isSocketOnRelay(socketID: "sock-1"))
    }

    // MARK: - R-17D SupervisorHandle Hub Failover, Failback Probe & Machine Interest Folding

    func testR17D_SupervisorHubFailoverStandbyPromotionFailbackProbeAndInterestFolding() throws {
        let spy = Wire1SpyBridge()
        spy.configureAutoFailover(from: "hub-a", to: "hub-b")
        let gov = LiveMobileSocketGovernor(supervisorBridge: spy)

        try gov.configureHubFailover(NativeHubFailoverConfig(graceMs: 5_000, failbackStableMs: 10_000))
        XCTAssertEqual(spy.failoverConfig?.graceMs, 5_000)

        let synced = gov.syncHubFailoverCandidates(
            preferredHubID: "hub-a",
            candidates: [NativeHubCandidate(environmentID: "hub-a"), NativeHubCandidate(environmentID: "hub-b"), NativeHubCandidate(environmentID: "peer-c")],
            nowMs: 1_000
        )
        XCTAssertEqual(synced?.preferredHubID, "hub-a")
        XCTAssertEqual(synced?.standbyCandidates, ["hub-b", "peer-c"])
        _ = gov.setHomeEnvironmentID("hub-a")

        // Primary hub goes down -> fails over to standby hub-b, watched IDs include both hub-b & hub-a.
        let down = gov.reportHubHealth(environmentID: "hub-a", health: .down, nowMs: 12_000)
        XCTAssertEqual(down.state?.activeHubID, "hub-b")
        XCTAssertEqual(down.state?.failedOver, true)
        XCTAssertEqual(down.state?.failoverReason, .preferredUnreachable)
        XCTAssertEqual(gov.currentHomeEnvironmentID, "hub-b")
        XCTAssertEqual(gov.hubFailoverWatchedIDs(), ["hub-b", "hub-a"])
        XCTAssertEqual(gov.hubFailoverNextDeadlineMs(nowMs: 12_000), 27_000)

        // Reserving Direct slot (Socket #2) disables failback probe; releasing Direct re-enables failback probe.
        let dialPeer = gov.requestDial(environmentID: "peer-c", socketID: "sock-peer-c", routeKind: .relay, demand: .explicitDirect)
        if case .allow(let role, _) = dialPeer { XCTAssertEqual(role, .direct) } else { XCTFail("Expected direct allow") }
        XCTAssertEqual(spy.failbackProbeAllowedHistory.last, false)
        XCTAssertNil(gov.hubFailoverState().failbackProbeID)

        gov.releaseSocket(environmentID: "peer-c", socketID: "sock-peer-c")
        XCTAssertEqual(spy.failbackProbeAllowedHistory.last, true)
        XCTAssertEqual(gov.hubFailoverState().failbackProbeID, "hub-a")

        // Fold machine interest enforces MAX_ACTIVE_MOBILE_SOCKETS = 2 and hidden -> Summary.
        let plan = gov.foldMachineInterest(NativeMachineInterestInput(
            tab: .threads, routeEnvironmentID: "peer-c", visibleEnvironmentIDs: ["hub-b", "peer-c"], hidden: false
        ), nowMs: 20_000)
        XCTAssertEqual(plan.maxActiveSockets, 2)
        XCTAssertEqual(plan.homeHubID, "hub-b")
        XCTAssertEqual(plan.directPeerID, "peer-c")
        XCTAssertEqual(plan.activeTargets.count, 2)
        XCTAssertEqual(gov.foldInterestLevels([.summary, .visible, .focus], hidden: false), .focus)
        XCTAssertEqual(gov.foldInterestLevels([.focus, .visible], hidden: true), .summary)

        // Preferred hub recovers -> fails back cleanly to hub-a.
        let recovered = gov.reportHubHealth(environmentID: "hub-a", health: .healthy, nowMs: 40_000)
        XCTAssertEqual(recovered.state?.failedOver, false)
        XCTAssertEqual(recovered.state?.activeHubID, "hub-a")
        XCTAssertEqual(gov.currentHomeEnvironmentID, "hub-a")

        // Explicit promoteStandbyHub promotes hub-b to preferred.
        let promoted = gov.promoteStandbyHub(environmentID: "hub-b", nowMs: 50_000)
        XCTAssertEqual(promoted.state?.preferredHubID, "hub-b")
        XCTAssertEqual(gov.currentHomeEnvironmentID, "hub-b")
    }

    func testR17D_EndToEndClientPromotesAndDialsStandbyHubOnPrimaryDisconnect() async throws {
        let bridge = Wire1SpyBridge()
        bridge.inner.openSocketHandler = { _, _, _ in NativeChangeBatch(changes: [], hasMore: false) }
        bridge.configureAutoFailover(from: "env-hub-1", to: "env-standby-2")
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1", "env-standby-2"], reconnectBase: 5.0, reconnectMax: 10.0)

        _ = try await client.loadWorkspaceSnapshot()
        let primarySock = try XCTUnwrap(bridge.openedSocketIDs.first)
        XCTAssertEqual(bridge.openedEnvIDs.first, "env-hub-1")

        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: primarySock, state: "connected", detail: nil)], hasMore: false))
        await client.waitForDrainIdle()

        // Primary drops -> R-17D reports down -> standby env-standby-2 promoted and dialed automatically!
        bridge.setAutoConnectFromAttempt(2)
        bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(environmentID: "env-hub-1", socketID: primarySock, state: "disconnected", detail: "closeCode=1006")], hasMore: false))
        await client.waitForDrainIdle()

        XCTAssertTrue(bridge.openedEnvIDs.contains("env-standby-2"), "Client must dial promoted R-17D standby hub")
        XCTAssertEqual(client.socketGovernor.currentHomeEnvironmentID, "env-standby-2")
    }

    @MainActor
    func testR17D_HubNodesServiceSurfacesActiveStandbyAndRefusesLocalUiOnly() async throws {
        let bridge = Wire1SpyBridge()
        bridge.configureAutoFailover(from: "env-hub-1", to: "env-standby-2")
        let client = makeClient(bridge: bridge, machineIDs: ["env-hub-1", "env-standby-2"])
        client.ensureRustFFIBridgesAttached()
        _ = client.socketGovernor.reportHubHealth(environmentID: "env-hub-1", health: .down, nowMs: 1_000)

        let service = LiveSettingsHubNodesService(client: client, machines: { [] })
        do {
            try await service.removeNode(hubID: "env-hub-1", nodeID: "env-standby-2")
            XCTFail("Expected LocalUiOnly refusal")
        } catch {
            XCTAssertTrue("\(error)".contains("desktop or web"))
        }
        let snap = try await service.loadSnapshot(hubID: "env-hub-1", hubLabel: "Home Mac", hubConnected: false)
        XCTAssertEqual(snap.hubID, "env-hub-1")
        XCTAssertTrue(snap.supportsDeviceList)
    }
}
