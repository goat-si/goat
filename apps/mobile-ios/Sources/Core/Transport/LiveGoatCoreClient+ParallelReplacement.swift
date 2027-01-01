import Foundation
#if canImport(Network)
import Network
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Transport helpers for parallel socket replacement, total network loss fast-fail,
/// foreground healthy-tunnel preservation, and reconnect `cardCursor` retention.
extension LiveGoatCoreClient {
    /// Resolves the freshest valid `subscribe_cards` cursor across reconnects without discarding
    /// previously synced state. Callers must gate on the atomic `isZeroIdle` decision rather than
    /// re-reading `supportsZeroIdle` here, which would race with a concurrent `phone_hello`.
    func resolvedReconnectCardsCursor(for environmentID: String, replayedCursor: String?) -> String? {
        let freshest: String?
        if frames.hasLiveCards(environmentID: environmentID),
           let liveCursor = frames.cardCursorStore.cursor(for: environmentID),
           !liveCursor.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            freshest = liveCursor
        } else if let coldCursor = resolvedColdStartCardsCursor(for: environmentID),
                  !coldCursor.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            freshest = coldCursor
        } else {
            freshest = replayedCursor?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false ? replayedCursor : nil
        }
        if let freshest, freshest != replayedCursor {
            frames.rpcSession.updateSubscriptionCursor(environmentID: environmentID, topic: "subscribe_cards", cursor: freshest)
        }
        return freshest
    }

    /// Preserves healthy Pen tunnels on brief foreground resumes when no network transition occurred
    /// while backgrounded; only retires stale tunnels (or wakes supervisor) instead of nuking every tunnel.
    func retirePenTunnelsForForegroundResume(
        hasConnectedSockets: Bool,
        hadPendingRoamingRecovery: Bool,
        isShortBackground: Bool,
        nowMs: UInt64
    ) {
        if hasConnectedSockets && !hadPendingRoamingRecovery && isShortBackground && !isNetworkMarkedOffline {
            if let roaming = bridge as? any PenRoamingBridgeProtocol {
                if let retired = roaming.penRetireStaleTunnels() {
                    GoatCoreLog.info("Foreground resume preserved healthy tunnels staleRetired=\(retired)")
                } else {
                    GoatCoreLog.info("Foreground resume preserved healthy tunnels (skipping full penRetireTunnels)")
                }
            } else if let sup = bridge as? any NativeSupervisorBridgeProtocol {
                sup.syncSupervisorForegroundWake(nowMs: nowMs)
            }
            return
        }
        resetPenPathsForRoaming(reason: "foreground", preferStaleOnly: hasConnectedSockets && !hadPendingRoamingRecovery)
    }

    /// Dials a replacement Pen socket alongside an open socket without closing or flipping the live
    /// socket offline until the replacement connects. If the replacement fails (e.g., captive portal
    /// or unreachable direct path), the working live socket continues undisturbed.
    @discardableResult
    func dialParallelReplacementSocket(for environmentID: String, replaceReason: String) -> Bool {
        let target: (PersistedPairedMachineRecord, String, LiveMobileSocketGovernor.Demand)? = lock.withLock {
            guard let rec = pairedMachines[environmentID],
                  let liveSocket = socketIDByEnv[environmentID],
                  pendingSocketIDByEnv[environmentID] == nil,
                  !revokedEnvIDs.contains(environmentID) else { return nil }
            let demand: LiveMobileSocketGovernor.Demand =
                (socketGovernor.currentHomeEnvironmentID == environmentID) ? .homeOrExisting : .explicitDirect
            return (rec, liveSocket, demand)
        }
        guard let (record, liveSocket, demand) = target else { return false }
        let overrides = machineStore.currentOverrides()
        guard !overrides.isDisabled(environmentID) else { return false }
        let effective = machineStore.effectiveRecord(for: record, overrides: overrides)
        guard let phoneIdentity = try? LiveGoatCoreClientPairing.loadPhoneIdentity(for: effective, bridge: bridge, store: machineStore) else {
            return false
        }
        let gen = lock.withLock { () -> UInt64 in
            let next = (socketGenerationByEnv[effective.environmentID] ?? 0) + 1
            socketGenerationByEnv[effective.environmentID] = next
            return next
        }
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: effective, generation: gen, localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: MobileWireRoutingBridge.resolvePenRelays(
                relays: effective.relays, directEndpoints: effective.direct, defaultRelays: bridge.compiledRelays()
            )
        )
        let routeKind = LiveMobileSocketGovernor.RouteKind.from(ConnectionRouteKind(rawValue: effective.routeKindRaw) ?? .penRelay)
        switch socketGovernor.requestDial(
            environmentID: effective.environmentID,
            socketID: req.socketID,
            routeKind: routeKind,
            demand: demand,
            allowParallelForSameEnv: true
        ) {
        case .denyOverCap, .denyDisabled:
            return false
        case .allow(_, let evicted):
            applyGovernorEvictions(evicted)
        }

        let installed = lock.withLock { () -> Bool in
            guard socketIDByEnv[environmentID] == liveSocket, pendingSocketIDByEnv[environmentID] == nil else { return false }
            if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: environmentID), interrupted != req.socketID {
                recordSupersededSocketLocked(environmentID: environmentID, socketID: interrupted)
            }
            supersededSocketIDsByEnv[environmentID]?.removeAll { $0 == req.socketID }
            pendingSocketIDByEnv[environmentID] = req.socketID
            return true
        }
        guard installed else {
            socketGovernor.releaseSocket(environmentID: environmentID, socketID: req.socketID)
            return false
        }

        recordParallelReplacementIntent(environmentID: environmentID, pendingSocketID: req.socketID, reason: replaceReason)
        recordPendingDialTimestamp(environmentID: environmentID, socketID: req.socketID)
        socketKeys.note(socketID: req.socketID, noisePubB64: req.remoteNoisePubB64)
        do {
            try bridge.openManagedSocket(environmentID: environmentID, request: req)
            return true
        } catch {
            clearParallelReplacementIntent(environmentID: environmentID, pendingSocketID: req.socketID)
            clearPendingDialTimestamp(environmentID: environmentID)
            socketGovernor.releaseSocket(environmentID: environmentID, socketID: req.socketID)
            lock.withLock {
                if pendingSocketIDByEnv[environmentID] == req.socketID {
                    pendingSocketIDByEnv.removeValue(forKey: environmentID)
                    recordSupersededSocketLocked(environmentID: environmentID, socketID: req.socketID)
                }
            }
            GoatCoreLog.warning("Parallel replacement dial failed to open env=\(environmentID) reason=\(replaceReason): \(error)")
            return false
        }
    }

    /// Handles sustained total network loss (`NWPath.Status.unsatisfied`, e.g., subway tunnel):
    /// fails in-flight RPCs/writes immediately instead of hanging 15–45s, closes dead sockets and
    /// pending dials cleanly, pauses useless offline dial storming, and preserves valid `cardCursor`
    /// and retained subscriptions for fast resume once network connectivity returns.
    public func handleTotalNetworkLoss(reason: String = "nwpath-unsatisfied") {
        markNetworkOfflineState(true)
        reconnectQueue.async { [weak self] in
            self?.performTotalNetworkLossOnReconnectQueue(reason: reason)
        }
    }

    private func performTotalNetworkLossOnReconnectQueue(reason: String) {
        guard isNetworkMarkedOffline else { return }
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        let snapshot = lock.withLock { () -> (
            active: [(envID: String, socketID: String)],
            pending: [(envID: String, socketID: String, generation: UInt64)],
            timers: [DispatchWorkItem],
            allEnvs: [String]
        ) in
            let active = machineOrder.compactMap { envID -> (String, String)? in
                guard let sock = socketIDByEnv.removeValue(forKey: envID) else { return nil }
                recordSupersededSocketLocked(environmentID: envID, socketID: sock)
                subscribedThreadsByEnv.removeValue(forKey: envID)
                lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                if !revokedEnvIDs.contains(envID) { connectionStatusByEnv[envID] = .offline }
                return (envID, sock)
            }
            let pending = machineOrder.compactMap { envID -> (String, String, UInt64)? in
                guard let sock = pendingSocketIDByEnv.removeValue(forKey: envID) else { return nil }
                recordSupersededSocketLocked(environmentID: envID, socketID: sock)
                if !revokedEnvIDs.contains(envID) { connectionStatusByEnv[envID] = .offline }
                return (envID, sock, socketGenerationByEnv[envID] ?? 0)
            }
            for (envID, interrupted) in interruptedSocketIDByEnv {
                recordSupersededSocketLocked(environmentID: envID, socketID: interrupted)
            }
            interruptedSocketIDByEnv.removeAll()
            let timers = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll()
            reconnectTokenByEnv.removeAll()
            let allEnvs = Array(Set(machineOrder).union(pendingRPCs.values.map(\.environmentID)).union(inFlightReadRPCs.keys.map(\.environmentID)))
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            return (active, pending, timers, allEnvs)
        }

        disarmForegroundReconnectWatchdog()
        connectionRecovery.disarmHeartbeat()
        cancelAllActiveProbesForNetworkLoss()
        snapshot.timers.forEach { $0.cancel() }

        for entry in snapshot.pending {
            clearParallelReplacementIntent(environmentID: entry.envID, pendingSocketID: entry.socketID)
            clearPendingDialTimestamp(environmentID: entry.envID)
            socketGovernor.releaseSocket(environmentID: entry.envID, socketID: entry.socketID)
            _ = cancelSupersededPendingDial(socketID: entry.socketID, generation: entry.generation, reason: reason)
        }

        for entry in snapshot.active {
            clearParallelReplacementIntent(environmentID: entry.envID, pendingSocketID: nil)
            socketGovernor.releaseSocket(environmentID: entry.envID, socketID: entry.socketID)
            bridge.closeManagedSocket(socketID: entry.socketID, reason: reason)
            // `isRevoked: false` preserves `cardCursorStore` and retained subscriptions across network loss.
            performSocketClosedTeardown(
                environmentID: entry.envID, socketID: entry.socketID, wasActive: true, closeCode: 1006, isRevoked: false
            )
            _ = socketGovernor.reportHubHealth(environmentID: entry.envID, health: .down, nowMs: nowMs)
        }

        // Fail any remaining in-flight RPCs/writes across all environments immediately instead of hanging 15–45s.
        for envID in snapshot.allEnvs {
            failPendingRPCs(for: envID, error: GoatCoreError.environmentOffline(environmentID: envID))
        }
        notifyWorkspaceChangedCoalesced(urgent: true)
        GoatCoreLog.warning("Total network loss handled reason=\(reason) closedActive=\(snapshot.active.count) cancelledPending=\(snapshot.pending.count)")
    }

    public func handleNetworkPathSatisfied() { handleNetworkPathSatisfied(isExpensive: nil, isCaptiveOrConstrained: false) }

    public func handleNetworkPathSatisfied(isExpensive: Bool?) {
        handleNetworkPathSatisfied(isExpensive: isExpensive, isCaptiveOrConstrained: false)
    }

    public func handleNetworkPathSatisfied(isExpensive: Bool?, isCaptiveOrConstrained: Bool) {
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        markNetworkOfflineState(false)
        let state = roamingState, isAway = isEffectivelyBackgrounded()
        if !isCaptiveOrConstrained {
            state.noteNetworkPath(isExpensive: isExpensive, isDeferred: isAway)
            (bridge as? any PenRoamingBridgeProtocol)?.evictIdleHttpSessions()
        } else {
            state.noteNetworkPath(isExpensive: nil, isDeferred: false)
        }
        reconnectQueue.async { [weak self] in
            guard let self else { return }
            if let sup = self.bridge as? any NativeSupervisorBridgeProtocol {
                sup.syncSupervisorNetworkPathChanged(nowMs: nowMs)
                _ = self.socketGovernor.resetHubFailoverFailures(nowMs: nowMs)
            }
            if !isCaptiveOrConstrained {
                self.resetPenPathsForRoaming(reason: "network-changed")
            } else {
                GoatCoreLog.info("Captive/constrained path transition; preserving working relay tunnels")
            }
            if isAway || self.isEffectivelyBackgrounded() {
                GoatCoreLog.info("Network path changed while backgrounded; deferring redial until foreground")
                return
            }
            self.cancelAllPendingDialsForFreshRace(reason: "network-changed")
            if !isCaptiveOrConstrained && state.takeDirectUpgrade() { self.recycleRelaySocketsForDirectRace() }
            self.retryOfflineMachinesOnReconnectQueue(reason: "network-changed")
            // A socket opened over the old network can look connected and be dead. A probe that is already on its way decides sooner.
            self.probeConnectedSocketsOnReconnectQueue(reason: "network-changed") { envID, socketID in
                self.roamingState.isProbing(environmentID: envID, socketID: socketID)
            }
            self.scheduleFailoverDeadlineTimerIfNeeded()
            self.armForegroundReconnectWatchdogIfNeeded()
            self.armConnectionHeartbeatIfNeeded()
        }
    }

    func recycleRelaySocketsForDirectRace() {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        let active: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }
        var dialed = 0
        for e in active where roaming.isSocketOnRelay(socketID: e.socketID) {
            if dialParallelReplacementSocket(for: e.envID, replaceReason: "roaming-direct-upgrade") { dialed += 1 }
        }
        if dialed > 0 { notifyWorkspaceChanged() }
    }

    func startNetworkPathMonitoring() {
        #if canImport(UIKit)
        let observer = NotificationCenter.default.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: nil) { [weak self] _ in
            self?.handleSceneDidEnterBackground()
        }
        if let prev = roamingState.setBackgroundObserver(observer) { NotificationCenter.default.removeObserver(prev) }
        #endif
        #if canImport(Network)
        let monitorQueue = DispatchQueue(label: "si.goat.native.live-client.network-monitor", qos: .utility)
        let debouncer = MobileNetworkPathDebouncer(
            queue: monitorQueue,
            onSatisfiedChange: { [weak self] isExpensive, isCaptiveOrConstrained in
                self?.handleNetworkPathSatisfied(isExpensive: isExpensive, isCaptiveOrConstrained: isCaptiveOrConstrained)
            },
            onTotalNetworkLoss: { [weak self] in
                self?.handleTotalNetworkLoss(reason: "nwpath-unsatisfied")
            }
        )
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { path in
            debouncer.observe(MobileNetworkPathSnapshot.from(path))
        }
        monitor.start(queue: monitorQueue)
        lock.withLock {
            networkMonitorCancel = {
                debouncer.cancel()
                monitor.cancel()
            }
        }
        #endif
    }

    func stopReconnectAndNetworkMonitoring() {
        stopConnectionRecovery()
        if let state = LiveReconnectRoamingAssociation.existingState(for: self) {
            if let obs = state.setBackgroundObserver(nil) { NotificationCenter.default.removeObserver(obs) }
            state.disarmWatchdog()?.cancel()
            state.disarmFailoverTimer()?.cancel()
            cancelAllActiveProbesForNetworkLoss()
        }
        let (items, cancelMonitor) = lock.withLock { () -> ([DispatchWorkItem], (@Sendable () -> Void)?) in
            let pending = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll(); reconnectTokenByEnv.removeAll()
            let cancel = networkMonitorCancel; networkMonitorCancel = nil
            return (pending, cancel)
        }
        items.forEach { $0.cancel() }
        cancelMonitor?()
    }

    func applyGovernorEvictions(_ evicted: [LiveMobileSocketGovernor.EvictedSocket]) {
        guard !evicted.isEmpty else { return }
        var toClose: [(socketID: String, envID: String, reason: String, wasActive: Bool)] = []
        lock.withLock {
            for item in evicted {
                let wasActive = socketIDByEnv[item.environmentID] == item.socketID
                if wasActive {
                    socketIDByEnv.removeValue(forKey: item.environmentID)
                    subscribedThreadsByEnv.removeValue(forKey: item.environmentID)
                    lastDrainedSocketIDByEnv.removeValue(forKey: item.environmentID)
                }
                if pendingSocketIDByEnv[item.environmentID] == item.socketID { pendingSocketIDByEnv.removeValue(forKey: item.environmentID) }
                if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: item.environmentID) {
                    recordSupersededSocketLocked(environmentID: item.environmentID, socketID: interrupted)
                }
                recordSupersededSocketLocked(environmentID: item.environmentID, socketID: item.socketID)
                reconnectWorkItemByEnv.removeValue(forKey: item.environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: item.environmentID); reconnectAttemptByEnv.removeValue(forKey: item.environmentID)
                if socketIDByEnv[item.environmentID] == nil && pendingSocketIDByEnv[item.environmentID] == nil {
                    connectionStatusByEnv[item.environmentID] = .offline
                }
                toClose.append((item.socketID, item.environmentID, item.reason.rawValue, wasActive))
            }
            invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
        }
        for e in toClose {
            clearPendingDialTimestamp(environmentID: e.envID)
            bridge.closeManagedSocket(socketID: e.socketID, reason: e.reason)
            bridge.syncSupervisorDisconnectHost(e.envID)
            performSocketClosedTeardown(environmentID: e.envID, socketID: e.socketID, wasActive: e.wasActive, closeCode: nil, isRevoked: false)
        }
        notifyWorkspaceChangedCoalesced(urgent: false)
    }
}
