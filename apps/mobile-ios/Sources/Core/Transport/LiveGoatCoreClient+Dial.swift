import Foundation

/// Opens the socket of a machine. While another one still carries the machine, the new one is a replacement beside it: the old
/// socket keeps its subscriptions and requests until the new one is connected, and only then takes its leave.
extension LiveGoatCoreClient {
    func connectMachineSocket(_ machine: PersistedPairedMachineRecord, demand: LiveMobileSocketGovernor.Demand) throws {
        ensureRustFFIBridgesAttached()
        let overrides = machineStore.currentOverrides()
        enforceDisabledOverrides(overrides.disabledEnvironmentIDs)
        guard !overrides.isDisabled(machine.environmentID) else { return }
        // Every dial comes through here, so nothing can ask a relay again before its time.
        if let untilMs = dialBlockedUntilMs(environmentID: machine.environmentID) {
            return dialAfterBlock(environmentID: machine.environmentID, untilMs: untilMs)
        }
        let effective = machineStore.effectiveRecord(for: machine, overrides: overrides)
        if MobileWireRoutingBridge.isValidHostEnvironmentID(effective.environmentID) {
            frames.catalog.recordLocalNodeID(effective.environmentID, forTransport: effective.environmentID)
        }
        let isReplacement = lock.withLock { socketIDByEnv[effective.environmentID] != nil }
        if !isReplacement { frames.memory.clear(effective.environmentID) }
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: effective, bridge: bridge, store: machineStore)
        let (previousGen, gen) = lock.withLock { () -> (UInt64, UInt64) in
            let prev = socketGenerationByEnv[effective.environmentID] ?? 0
            socketGenerationByEnv[effective.environmentID] = prev + 1
            return (prev, prev + 1)
        }
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: effective, generation: gen, localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: MobileWireRoutingBridge.resolvePenRelays(relays: effective.relays, directEndpoints: effective.direct, defaultRelays: bridge.compiledRelays())
        )
        let routeKind = LiveMobileSocketGovernor.RouteKind.from(ConnectionRouteKind(rawValue: effective.routeKindRaw) ?? .penRelay)
        switch socketGovernor.requestDial(
            environmentID: effective.environmentID, socketID: req.socketID, routeKind: routeKind, demand: demand, besideLive: isReplacement
        ) {
        case .denyOverCap, .denyDisabled:
            lock.withLock { reconnectWorkItemByEnv.removeValue(forKey: effective.environmentID)?.cancel(); reconnectTokenByEnv.removeValue(forKey: effective.environmentID) }
            return
        case .allow(_, let evicted):
            applyGovernorEvictions(evicted)
        }
        let replacedPending = lock.withLock { () -> String? in
            reconnectWorkItemByEnv.removeValue(forKey: machine.environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: machine.environmentID)
            let prev = pendingSocketIDByEnv[machine.environmentID]
            pendingSocketIDByEnv[machine.environmentID] = req.socketID
            if socketIDByEnv[machine.environmentID] == nil {
                connectionStatusByEnv[machine.environmentID] = .connecting
                subscribedThreadsByEnv.removeValue(forKey: machine.environmentID)
            }
            workspaceStateGeneration &+= 1
            return prev == req.socketID ? nil : prev
        }
        recordPendingDialTimestamp(environmentID: machine.environmentID, socketID: req.socketID)
        if let replacedPending { _ = cancelSupersededPendingDial(socketID: replacedPending, generation: previousGen, reason: "superseded-pending") }
        socketKeys.note(socketID: req.socketID, noisePubB64: req.remoteNoisePubB64)
        reportLink(.connecting, environmentID: machine.environmentID, socketID: req.socketID)
        do {
            try bridge.openManagedSocket(environmentID: machine.environmentID, request: req)
            armForegroundReconnectWatchdogIfNeeded()
        } catch {
            clearPendingDialTimestamp(environmentID: machine.environmentID)
            let wasGoverned = socketGovernor.shouldAutoReconnect(environmentID: machine.environmentID)
            socketGovernor.releaseSocket(environmentID: machine.environmentID, socketID: req.socketID)
            let shouldRetry = lock.withLock { () -> Bool in
                if pendingSocketIDByEnv[machine.environmentID] == req.socketID { pendingSocketIDByEnv.removeValue(forKey: machine.environmentID) }
                if socketIDByEnv[machine.environmentID] == nil { connectionStatusByEnv[machine.environmentID] = .offline }
                workspaceStateGeneration &+= 1
                return wasGoverned && pairedMachines[machine.environmentID] != nil && !revokedEnvIDs.contains(machine.environmentID)
            }
            reportLink(.closed(closeCode: 1006, retryAtMs: nil), environmentID: machine.environmentID, socketID: req.socketID)
            closeCondemnedSocket(environmentID: machine.environmentID)
            notifyWorkspaceChanged()
            if shouldRetry {
                scheduleReconnectBackoff(for: machine.environmentID)
                armForegroundReconnectWatchdogIfNeeded()
            }
            throw error
        }
    }

    // MARK: - Replacements

    /// Dials a second socket beside one that may be dead. An upload keeps its link for itself.
    @discardableResult
    func dialReplacement(environmentID: String, beside socketID: String, reason: ReplacementReason) -> Bool {
        guard !isEffectivelyBackgrounded(), dialBlockedUntilMs(environmentID: environmentID) == nil,
              let record: PersistedPairedMachineRecord = lock.withLock({
                  guard socketIDByEnv[environmentID] == socketID, pendingSocketIDByEnv[environmentID] == nil,
                        !revokedEnvIDs.contains(environmentID) else { return nil }
                  return pairedMachines[environmentID]
              }), !isUploading(environmentID: environmentID, socketID: socketID) else { return false }
        GoatCoreLog.info("Dialing a replacement env=\(environmentID) beside=\(socketID) reason=\(reason.rawValue)")
        roamingState.noteReplacement(environmentID: environmentID, reason: reason)
        do { try connectMachineSocket(record) } catch { return false }
        return true
    }

    /// The old socket answered first, so the one beside it is not needed. One that was dialed for a better route goes on.
    func cancelNeedlessReplacement(environmentID: String) {
        roamingState.condemn(environmentID: environmentID, socketID: nil)
        guard roamingState.replacementReason(environmentID: environmentID)?.endsWhenOldSocketAnswers == true else { return }
        cancelReplacement(environmentID: environmentID)
    }

    func cancelReplacement(environmentID: String) {
        guard let pending: (socketID: String, generation: UInt64) = lock.withLock({
            guard socketIDByEnv[environmentID] != nil, let socketID = pendingSocketIDByEnv.removeValue(forKey: environmentID) else { return nil }
            return (socketID, socketGenerationByEnv[environmentID] ?? 0)
        }) else { return }
        giveUpDial(environmentID: environmentID, socketID: pending.socketID, generation: pending.generation)
    }

    /// Ends a dial that no longer counts as on its way.
    func giveUpDial(environmentID: String, socketID: String, generation: UInt64) {
        clearPendingDialTimestamp(environmentID: environmentID)
        socketGovernor.releaseSocket(environmentID: environmentID, socketID: socketID)
        _ = cancelSupersededPendingDial(socketID: socketID, generation: generation)
        reportGivenUp(environmentID: environmentID, socketID: socketID)
    }

    /// A dial was given up just after it connected. Rust gave it the machine at that moment and drops every later frame of the socket before
    /// it, so neither can go on, and the machine is dialed again. Returns false when the socket carries the machine after all.
    func endCancelledDialThatConnected(environmentID: String, socketID: String) -> Bool {
        let live = lock.withLock { socketIDByEnv[environmentID] }
        guard live != socketID else { return false }
        bridge.closeManagedSocket(socketID: socketID, reason: "superseded-pending")
        // It may have said hello, and has no other end that would forget that.
        defer { performSocketClosedTeardown(environmentID: environmentID, socketID: socketID, wasActive: true, closeCode: nil, isRevoked: false) }
        guard let live, teardownLiveSocketForReconnect(environmentID: environmentID, socketID: live, reason: "fenced-by-cancelled-dial") else { return true }
        notifyWorkspaceChanged()
        retryOfflineMachinesImmediately(reason: "fenced-by-cancelled-dial")
        return true
    }

    /// Nothing may be dialed now, so nothing would take the place of the socket that is open.
    func mustKeepOpenSocket(environmentID: String) -> Bool {
        dialBlockedUntilMs(environmentID: environmentID) != nil && lock.withLock { socketIDByEnv[environmentID] != nil }
    }

    /// The replacement is connected and carries the machine from here on. What still waited on the old socket fails, so its caller
    /// can decide. Nothing is sent again on its own: a secret or a channel change could run twice.
    func retireReplacedSocket(environmentID: String, socketID: String) {
        let reason = roamingState.replacementReason(environmentID: environmentID)?.rawValue ?? "replaced"
        endProbe(environmentID: environmentID)
        roamingState.condemn(environmentID: environmentID, socketID: nil)
        connectionRecovery.forgetThreads(environmentID: environmentID)
        frames.rpcSession.onSocketClosed(environmentID: environmentID, socketID: socketID, closeCode: nil)
        lock.withLock { _ = pushCoalesceSentSocketIDs.remove(socketID) }
        presenceAndPush.clearSocket(socketID)
        sealedPush.forgetSocket(socketID)
        frames.memory.clear(environmentID, socketID: socketID)
        frames.livePreview.handleDisconnected(environmentID: environmentID, socketID: socketID)
        cancelRemoteProviderHydrations(forTransport: environmentID)
        failPendingRPCs(for: environmentID, on: socketID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
        bridge.closeManagedSocket(socketID: socketID, reason: reason)
        GoatCoreLog.info("A replacement took over env=\(environmentID) closed=\(socketID) reason=\(reason)")
    }

    /// A replacement that did not get through changes nothing for the socket beside it. Returns false for any other socket, and when the
    /// machine removed this phone, which ends both.
    func endFailedReplacement(environmentID: String, socketID: String, isRevoked: Bool) -> Bool {
        let live: String? = lock.withLock {
            guard let live = socketIDByEnv[environmentID], live != socketID, pendingSocketIDByEnv[environmentID] == socketID else { return nil }
            pendingSocketIDByEnv.removeValue(forKey: environmentID)
            if isRevoked { pendingSocketIDByEnv[environmentID] = socketID; socketIDByEnv.removeValue(forKey: environmentID) }
            workspaceStateGeneration &+= 1
            return live
        }
        guard let live else { return false }
        if isRevoked {
            socketGovernor.releaseSocket(environmentID: environmentID, socketID: live)
            bridge.closeManagedSocket(socketID: live, reason: "unlisted")
            performSocketClosedTeardown(environmentID: environmentID, socketID: live, wasActive: true, closeCode: 4401, isRevoked: true)
            return false
        }
        clearPendingDialTimestamp(environmentID: environmentID)
        closeCondemnedSocket(environmentID: environmentID)
        return true
    }

    /// The old socket did not answer its probe while a replacement was on its way. That one failed too, so the old one goes now.
    func closeCondemnedSocket(environmentID: String) {
        guard let socketID = roamingState.takeCondemned(environmentID: environmentID),
              lock.withLock({ socketIDByEnv[environmentID] == socketID && pendingSocketIDByEnv[environmentID] == nil }) else { return }
        reconnectQueue.async { [weak self] in
            guard let self, !self.isEffectivelyBackgrounded() else { return }
            self.replaceDeadSocket(environmentID: environmentID, socketID: socketID)
        }
    }
}

/// Why a second socket is dialed beside one that is still open. The old socket is closed with this reason.
enum ReplacementReason: String, Sendable {
    /// The app came back, and the socket did not answer within a second.
    case wake = "foreground-replaced"
    /// The phone moved to another network.
    case pathChange = "network-changed"
    /// The network now allows a direct route, and the socket runs over a relay.
    case directRoute = "roaming-direct-upgrade"

    var endsWhenOldSocketAnswers: Bool { self != .directRoute }
}
