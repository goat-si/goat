import Foundation

extension LiveGoatCoreClient {
    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        let (machineToConnect, shouldPersistActive): (PersistedPairedMachineRecord?, Bool) = try lock.withLock {
            if let found = pairedMachines[id] {
                activeMachineID = id
                if let queuedIdx = botRefreshPendingQueue.firstIndex(where: { $0.envID == id }), queuedIdx > 0 {
                    let prioritized = botRefreshPendingQueue.remove(at: queuedIdx)
                    botRefreshPendingQueue.insert(prioritized, at: 0)
                }
                return (found, true)
            }
            let connected = Set(socketIDByEnv.keys)
            if let peer = frames.catalog.fleetPeer(nodeID: id, connectedTransports: connected) {
                activeMachineID = peer.nodeID
                // Never persist a transient fleet peer ID into Keychain activeMachineID.
                return (pairedMachines[peer.transportEnvironmentID], false)
            }
            throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
        }
        if shouldPersistActive {
            machineStore.saveActiveMachineID(id)
        }
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        socketGovernor.focusMachine(machineToConnect?.environmentID ?? id)
        bridge.syncSupervisorFocusHost(machineToConnect?.environmentID ?? id, nowMs: nowMs)
        lock.withLock { workspaceStateGeneration &+= 1 }
        if let machine = machineToConnect, lock.withLock({
            socketIDByEnv[machine.environmentID] == nil
                && pendingSocketIDByEnv[machine.environmentID] == nil
                && reconnectWorkItemByEnv[machine.environmentID] == nil
                && !revokedEnvIDs.contains(machine.environmentID)
        }) {
            _ = try? connectMachineSocket(machine, demand: .explicitDirect)
        }
        return try await loadWorkspaceSnapshot()
    }

    public func reconnectMachine(id: String) async throws -> MachineSummary {
        let machine = try lock.withLock { () -> PersistedPairedMachineRecord in
            guard let found = pairedMachines[id] else {
                throw GoatCoreError.rpcFailure(message: "Machine '\(id)' is not paired.")
            }
            return found
        }
        resetReconnectBackoff(for: id)
        if let oldSocket = lock.withLock({
            let sock = socketIDByEnv.removeValue(forKey: id) ?? pendingSocketIDByEnv.removeValue(forKey: id)
            lastDrainedSocketIDByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            return sock
        }) {
            socketGovernor.releaseSocket(environmentID: id, socketID: oldSocket)
            bridge.closeManagedSocket(socketID: oldSocket, reason: "reconnect")
            lock.withLock { _ = subscribedThreadsByEnv.removeValue(forKey: id) }
        }
        try connectMachineSocket(machine, demand: .explicitDirect)
        let liveStatus = lock.withLock { connectionStatusByEnv[id] ?? .connecting }
        return machine.toMachineSummary(status: liveStatus, activeThreadCount: 0)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        let oldSockets: [String] = lock.withLock {
            pairedMachines.removeValue(forKey: id)
            machineOrder.removeAll { $0 == id }
            connectionStatusByEnv.removeValue(forKey: id)
            subscribedThreadsByEnv.removeValue(forKey: id)
            cachedBotsRawJSONByEnv.removeValue(forKey: id)
            cachedRemotePoolBotsByHub.removeValue(forKey: id)
            if let hubOwner = frames.catalog.poolOwner(for: id) {
                cachedRemotePoolBotsByHub.removeValue(forKey: hubOwner.nodeID)
            }
            botsCacheGenerationByEnv[id] = (botsCacheGenerationByEnv[id] ?? 0) &+ 1
            reconnectWorkItemByEnv.removeValue(forKey: id)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: id)
            reconnectAttemptByEnv.removeValue(forKey: id)
            revokedEnvIDs.remove(id)
            outboxEmptyConfirmedEnvs.remove(id)
            outboxGenerationByEnv[id] = (outboxGenerationByEnv[id] ?? 0) &+ 1
            lastDrainedSocketIDByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
            if activeMachineID == id { activeMachineID = machineOrder.first }
            if lastConnectorsEnvironmentID == id { lastConnectorsEnvironmentID = nil }
            var socks: [String] = []
            if let activeSock = socketIDByEnv.removeValue(forKey: id) {
                socks.append(activeSock)
                _ = pushCoalesceSentSocketIDs.remove(activeSock)
            }
            if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: id) {
                socks.append(pendingSock)
                _ = pushCoalesceSentSocketIDs.remove(pendingSock)
            }
            workspaceStateGeneration &+= 1
            return socks
        }
        _ = socketGovernor.removeMachine(id)
        bridge.syncSupervisorDisconnectHost(id)
        for oldSocket in oldSockets {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "removed")
        }
        frames.clearEnvironment(id)
        historyPages.clearEnvironment(id)
        clearCachedTerminals(environmentID: id)
        notifyTerminalsChanged()
        fileTreeCache.clearEnvironment(id)
        presenceAndPush.clearEnvironment(id)
        sealedPush.forget(pairedAs: id)
        unregisterMediaProxyRoutes(environmentID: id)
        await GoatClientCacheStorage.live.removeMachineFiles(environmentID: id)
        let replacementHomeID: String? = lock.withLock {
            cachedUsageLedgerByEnv.removeValue(forKey: id)
            cachedPRListPagesByKey.removeAll()
            cachedPRStatsByKey.removeAll()
            if let existingHotShell = cachedHotShellSnapshot {
                let pruned = existingHotShell.removingMachine(id: id)
                cachedHotShellSnapshot = pruned
                hotShellLastPersistKey = ""
                hotShellLastPreBuildKey = ""
                hotShellStore.writeAsync(pruned)
            }
            // If activeMachineID pointed to a fleet peer whose only transport was the removed hub, reset it.
            if let active = activeMachineID, pairedMachines[active] == nil,
               frames.catalog.fleetPeer(nodeID: active, connectedTransports: Set(socketIDByEnv.keys)) == nil {
                activeMachineID = machineOrder.first
            }
            workspaceStateGeneration &+= 1
            let candidate = activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } ?? machineOrder.first
            return candidate
        }
        if socketGovernor.currentHomeEnvironmentID == nil, let nextHome = replacementHomeID {
            let promotedEvictions = socketGovernor.setHomeEnvironmentID(nextHome)
            applyGovernorEvictions(promotedEvictions)
            bridge.syncSupervisorHomeHost(nextHome)
        }
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: id, error: GoatCoreError.environmentOffline(environmentID: id))
        persistMachinesSnapshot()
        let persistedActive = lock.withLock { activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }
        machineStore.saveActiveMachineID(persistedActive)
        return try await loadWorkspaceSnapshot()
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await pairMachineInternal(input: input, externalIsCurrent: nil, onVerificationCode: nil)
    }

    public func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairMachineInternal(input: .pairingURI(link), externalIsCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    private func enqueueCancelAndClosePairingHandle(_ handleID: String) {
        let bridgeRef = bridge
        let group = pairingCancelGroup
        group.enter()
        pairingCancelQueue.async {
            defer { group.leave() }
            _ = try? bridgeRef.pairHttp(
                handleID: handleID,
                method: "POST",
                path: "/api/pen/pair/cancel",
                bodyText: nil,
                timeoutMs: 5_000
            )
            bridgeRef.pairClose(handleID: handleID)
        }
    }

    public func cancelActivePenPairing() {
        let handleToClose = lock.withLock { () -> String? in
            activePairingGeneration &+= 1
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            enqueueCancelAndClosePairingHandle(handleToClose)
        }
    }

    public func waitForPendingPairingCancels() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            pairingCancelGroup.notify(queue: pairingCancelQueue) {
                continuation.resume()
            }
        }
    }

    private func beginPairingAttempt(externalIsCurrent: (@Sendable () -> Bool)?) throws -> UInt64 {
        let (attemptGen, staleHandle) = try lock.withLock { () -> (UInt64, String?) in
            guard !Task.isCancelled, externalIsCurrent?() ?? true else {
                throw CancellationError()
            }
            activePairingGeneration &+= 1
            let next = activePairingGeneration
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return (next, handle)
        }
        if let staleHandle {
            enqueueCancelAndClosePairingHandle(staleHandle)
        }
        return attemptGen
    }

    private func cancelPairingAttemptIfCurrent(_ attemptGen: UInt64) {
        let handleToClose = lock.withLock { () -> String? in
            guard activePairingGeneration == attemptGen else { return nil }
            activePairingGeneration &+= 1
            guard activePairingHandleGeneration == attemptGen else { return nil }
            let handle = activePairingHandleID
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return handle
        }
        if let handleToClose {
            enqueueCancelAndClosePairingHandle(handleToClose)
        }
    }

    private func isPairingAttemptCurrent(
        _ attemptGen: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)? = nil
    ) -> Bool {
        guard externalIsCurrent?() ?? true else { return false }
        return lock.withLock { activePairingGeneration == attemptGen }
    }

    private func registerOpenedPairingHandle(
        _ handleID: String,
        generation: UInt64,
        externalIsCurrent: (@Sendable () -> Bool)?
    ) -> Bool {
        lock.withLock {
            guard activePairingGeneration == generation, externalIsCurrent?() ?? true else {
                return false
            }
            activePairingHandleID = handleID
            activePairingHandleGeneration = generation
            return true
        }
    }

    private func clearOpenedPairingHandle(_ handleID: String, generation: UInt64) -> Bool {
        lock.withLock {
            guard activePairingHandleID == handleID, activePairingHandleGeneration == generation else {
                return false
            }
            activePairingHandleID = nil
            activePairingHandleGeneration = 0
            return true
        }
    }

    private func pairMachineInternal(
        input: PairingMethodInput,
        externalIsCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: (@Sendable (String) -> Void)?
    ) async throws -> MachineSummary {
        let attemptGen = try beginPairingAttempt(externalIsCurrent: externalIsCurrent)
        let rawInput: String
        switch input {
        case .qrPayload(let value), .pairingURI(let value), .manualCode(let value):
            rawInput = value
        }
        let compiledRelays = bridge.compiledRelays()
        let parsed = try PairingLinkParser.parse(rawInput, compiledRelays: compiledRelays)
        switch parsed {
        case .penQR(let qr):
            let bridgeRef = bridge
            let storeRef = machineStore
            final class CommitEvictions: @unchecked Sendable {
                var evictedEnvIDs: [String] = []
                var evictedSockets: [String] = []
            }
            let evictions = CommitEvictions()
            let record = try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<PersistedPairedMachineRecord, any Error>) in
                    DispatchQueue.global(qos: .userInitiated).async {
                        do {
                            let paired = try LiveGoatCoreClientPairing.pairWithPenQR(
                                qr: qr,
                                bridge: bridgeRef,
                                store: storeRef,
                                onSasCode: { code in
                                    guard self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) else { return }
                                    onVerificationCode?(code)
                                },
                                isCurrent: { self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) },
                                onHandleOpened: { handleID in
                                    self.registerOpenedPairingHandle(
                                        handleID,
                                        generation: attemptGen,
                                        externalIsCurrent: externalIsCurrent
                                    )
                                },
                                onHandleClosed: { handleID in
                                    self.clearOpenedPairingHandle(handleID, generation: attemptGen)
                                },
                                onCommitRecord: { record in
                                    // Commit atomically under `lock` while the pairing Noise stream is still open:
                                    // if cancelled/superseded right before commit, return `false` so `defer` sends
                                    // `POST /api/pen/pair/cancel` before closing (#6752).
                                    self.lock.withLock { () -> Bool in
                                        guard self.activePairingGeneration == attemptGen,
                                              externalIsCurrent?() ?? true else {
                                            return false
                                        }
                                        if self.activePairingHandleGeneration == attemptGen {
                                            self.activePairingHandleID = nil
                                            self.activePairingHandleGeneration = 0
                                        }
                                        var closedSockets: [String] = []
                                        let stale = self.pairedMachines.values
                                            .filter { $0.nodeID == record.nodeID && $0.environmentID != record.environmentID }
                                            .map(\.environmentID)
                                        for oldEnv in stale {
                                            self.pairedMachines.removeValue(forKey: oldEnv)
                                            self.machineOrder.removeAll { $0 == oldEnv }
                                            self.connectionStatusByEnv.removeValue(forKey: oldEnv)
                                            self.subscribedThreadsByEnv.removeValue(forKey: oldEnv)
                                            self.cachedBotsRawJSONByEnv.removeValue(forKey: oldEnv)
                                            self.reconnectWorkItemByEnv.removeValue(forKey: oldEnv)?.cancel()
                                            self.reconnectTokenByEnv.removeValue(forKey: oldEnv)
                                            self.reconnectAttemptByEnv.removeValue(forKey: oldEnv)
                                            self.revokedEnvIDs.remove(oldEnv)
                                            if let oldActive = self.socketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldActive) }
                                            if let oldPending = self.pendingSocketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldPending) }
                                        }
                                        if self.pairedMachines[record.environmentID] != nil {
                                            if let oldActive = self.socketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldActive) }
                                            if let oldPending = self.pendingSocketIDByEnv.removeValue(forKey: record.environmentID) { closedSockets.append(oldPending) }
                                        }
                                        self.pairedMachines[record.environmentID] = record
                                        if !self.machineOrder.contains(record.environmentID) {
                                            self.machineOrder.append(record.environmentID)
                                        }
                                        self.activeMachineID = record.environmentID
                                        self.connectionStatusByEnv[record.environmentID] = .connecting
                                        self.reconnectWorkItemByEnv.removeValue(forKey: record.environmentID)?.cancel()
                                        self.reconnectTokenByEnv.removeValue(forKey: record.environmentID)
                                        self.reconnectAttemptByEnv.removeValue(forKey: record.environmentID)
                                        self.revokedEnvIDs.remove(record.environmentID)
                                        evictions.evictedEnvIDs = stale
                                        evictions.evictedSockets = closedSockets
                                        return true
                                    }
                                }
                            )
                            continuation.resume(returning: paired)
                        } catch {
                            if !self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent) {
                                continuation.resume(throwing: CancellationError())
                            } else {
                                continuation.resume(throwing: error)
                            }
                        }
                    }
                }
            } onCancel: {
                self.cancelPairingAttemptIfCurrent(attemptGen)
            }
            let evictedEnvIDs = evictions.evictedEnvIDs
            let evictedSockets = evictions.evictedSockets
            await waitForPendingPairingCancels()
            for oldSock in evictedSockets {
                bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
            }
            for oldEnv in evictedEnvIDs {
                frames.clearEnvironment(oldEnv)
            }
            persistMachinesSnapshot()
            machineStore.saveActiveMachineID(record.environmentID)
            lock.withLock { workspaceStateGeneration &+= 1 }
            if socketGovernor.currentHomeEnvironmentID == nil {
                let newlyPairedHomeEvictions = socketGovernor.setHomeEnvironmentID(record.environmentID)
                applyGovernorEvictions(newlyPairedHomeEvictions)
                bridge.syncSupervisorHomeHost(record.environmentID)
            }
            try connectMachineSocket(record, demand: .explicitDirect)
            notifyWorkspaceChangedCoalesced(urgent: true)
            let liveStatus = lock.withLock { connectionStatusByEnv[record.environmentID] ?? .connecting }
            return record.toMachineSummary(status: liveStatus, activeThreadCount: 0)

        case .pairingURI(_, _), .manualCode(_):
            throw GoatCoreError.invalidPairingInput(
                reason: "Scan or paste a GOAT Pen QR pairing link (`goat2://pair?pen=...`) to pair with a real host."
            )
        }
    }
}
