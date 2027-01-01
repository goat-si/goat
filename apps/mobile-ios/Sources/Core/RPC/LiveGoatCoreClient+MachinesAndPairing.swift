import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Machine '\(id)' is not paired."))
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
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Machine '\(id)' is not paired."))
            }
            return found
        }
        resetReconnectBackoff(for: id)
        let oldSockets: [String] = lock.withLock {
            var socks: [String] = []
            if let activeSock = socketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: activeSock)
                socks.append(activeSock)
            }
            if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: pendingSock)
                socks.append(pendingSock)
            }
            if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: interrupted)
            }
            lastDrainedSocketIDByEnv.removeValue(forKey: id)
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            return socks
        }
        if !oldSockets.isEmpty {
            for oldSocket in oldSockets {
                socketGovernor.releaseSocket(environmentID: id, socketID: oldSocket)
                bridge.closeManagedSocket(socketID: oldSocket, reason: "reconnect")
            }
            lock.withLock { _ = subscribedThreadsByEnv.removeValue(forKey: id) }
        }
        try connectMachineSocket(machine, demand: .explicitDirect)
        let liveStatus = lock.withLock { connectionStatusByEnv[id] ?? .connecting }
        return machine.toMachineSummary(status: liveStatus, activeThreadCount: 0)
    }

    public func removeMachine(id: String) async throws -> WorkspaceSnapshot {
        // The check goes first. A record without one is safe, a check without its record is not.
        guard machinePins.remove(environmentID: id, nodeID: lock.withLock { pairedMachines[id]?.nodeID }) else {
            throw GoatCoreError.rpcFailure(message: SecretVaultL10n.pick("이 컴퓨터를 지우지 못했어요. 폰 잠금을 풀고 다시 시도해 주세요.",
                                                                        "This computer could not be removed. Unlock the phone and try again."))
        }
        let overrides = machineStore.currentOverrides()
        let firstEnabledMachine: () -> String? = {
            self.machineOrder.first { self.pairedMachines[$0] != nil && !overrides.isDisabled($0) && !self.revokedEnvIDs.contains($0) }
                ?? self.machineOrder.first
        }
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
            if activeMachineID == id { activeMachineID = firstEnabledMachine() }
            if lastConnectorsEnvironmentID == id { lastConnectorsEnvironmentID = nil }
            var socks: [String] = []
            if let activeSock = socketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: activeSock)
                socks.append(activeSock)
                _ = pushCoalesceSentSocketIDs.remove(activeSock)
            }
            if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: pendingSock)
                socks.append(pendingSock)
                _ = pushCoalesceSentSocketIDs.remove(pendingSock)
            }
            if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: id) {
                recordSupersededSocketLocked(environmentID: id, socketID: interrupted)
            }
            workspaceStateGeneration &+= 1
            return socks
        }
        _ = socketGovernor.removeMachine(id)
        bridge.syncSupervisorDisconnectHost(id)
        for oldSocket in oldSockets {
            bridge.closeManagedSocket(socketID: oldSocket, reason: "removed")
        }
        clearLoadedData(environmentID: id)
        sealedPush.forget(pairedAs: id)
        await GoatClientCacheStorage.live.removeMachineFiles(environmentID: id)
        await clearCachedArtifacts(machineID: id)
        BotRosterDiskCache.shared.removeMachine(id)
        await BotKnownFaces.shared.removeMachine(id)
        dropFromSavedShell(environmentID: id)
        let replacementHomeID: String? = lock.withLock {
            // If activeMachineID pointed to a fleet peer whose only transport was the removed hub, reset it.
            if let active = activeMachineID, pairedMachines[active] == nil,
               frames.catalog.fleetPeer(nodeID: active, connectedTransports: Set(socketIDByEnv.keys)) == nil {
                activeMachineID = firstEnabledMachine()
            }
            workspaceStateGeneration &+= 1
            let candidate = activeMachineID.flatMap { pairedMachines[$0] != nil && !overrides.isDisabled($0) ? $0 : nil } ?? firstEnabledMachine()
            return candidate
        }
        if socketGovernor.currentHomeEnvironmentID == nil, let nextHome = replacementHomeID {
            let promotedEvictions = socketGovernor.setHomeEnvironmentID(nextHome)
            applyGovernorEvictions(promotedEvictions)
            bridge.syncSupervisorHomeHost(nextHome)
        }
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: id, error: GoatCoreError.environmentOffline(environmentID: id))
        await discardOwnedData(ofRemovedMachine: id)
        persistMachinesSnapshot()
        let persistedActive = lock.withLock { activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }
        machineStore.saveActiveMachineID(persistedActive)
        return try await loadWorkspaceSnapshot()
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        try await pairMachineInternal(input: input, context: .link, externalIsCurrent: nil, onVerificationCode: nil)
    }

    public func pairPenLink(
        _ link: String,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairPenLink(link, context: .link, isCurrent: isCurrent, onVerificationCode: onVerificationCode)
    }

    public func pairPenLink(
        _ link: String,
        context: PenPairingContext,
        isCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: @escaping @Sendable (String) -> Void
    ) async throws -> MachineSummary {
        try await pairMachineInternal(input: .pairingURI(link), context: context, externalIsCurrent: isCurrent, onVerificationCode: onVerificationCode)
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
        context: PenPairingContext,
        externalIsCurrent: (@Sendable () -> Bool)?,
        onVerificationCode: (@Sendable (String) -> Void)?
    ) async throws -> MachineSummary {
        let attemptGen = try beginPairingAttempt(externalIsCurrent: externalIsCurrent)
        // While the saved computers cannot be read, a computer that looks new may be one of them.
        let knowsSavedMachines = !hasPendingHydrationRetry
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
                var isNewMachine = false
                var committedRecord: PersistedPairedMachineRecord?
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
                                approvalKey: self.approvalKey,
                                nameFor: { self.pairedName(of: $0, source: context.source) },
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
                                onReview: { record in
                                    try self.askBeforeReplacingCheckedMachine(record, context: context) {
                                        self.isPairingAttemptCurrent(attemptGen, externalIsCurrent: externalIsCurrent)
                                    }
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
                                        let staleRecords = self.pairedMachines.values
                                            .filter { $0.nodeID == record.nodeID && $0.environmentID != record.environmentID }
                                        let stale = staleRecords.map(\.environmentID)
                                        let staleDirect = staleRecords.flatMap(\.direct)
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
                                            if let oldActive = self.socketIDByEnv.removeValue(forKey: oldEnv) {
                                                self.recordSupersededSocketLocked(environmentID: oldEnv, socketID: oldActive)
                                                closedSockets.append(oldActive)
                                            }
                                            if let oldPending = self.pendingSocketIDByEnv.removeValue(forKey: oldEnv) {
                                                self.recordSupersededSocketLocked(environmentID: oldEnv, socketID: oldPending)
                                                closedSockets.append(oldPending)
                                            }
                                            if let interrupted = self.interruptedSocketIDByEnv.removeValue(forKey: oldEnv) {
                                                self.recordSupersededSocketLocked(environmentID: oldEnv, socketID: interrupted)
                                            }
                                        }
                                        if self.pairedMachines[record.environmentID] != nil {
                                            if let oldActive = self.socketIDByEnv.removeValue(forKey: record.environmentID) {
                                                self.recordSupersededSocketLocked(environmentID: record.environmentID, socketID: oldActive)
                                                closedSockets.append(oldActive)
                                            }
                                            if let oldPending = self.pendingSocketIDByEnv.removeValue(forKey: record.environmentID) {
                                                self.recordSupersededSocketLocked(environmentID: record.environmentID, socketID: oldPending)
                                                closedSockets.append(oldPending)
                                            }
                                        }
                                        if let interrupted = self.interruptedSocketIDByEnv.removeValue(forKey: record.environmentID) {
                                            self.recordSupersededSocketLocked(environmentID: record.environmentID, socketID: interrupted)
                                        }
                                        let priorDirect: [String] = {
                                            var seen = Set<String>()
                                            var merged: [String] = []
                                            let existingDirect = (self.pairedMachines[record.environmentID]?.direct ?? []) + staleDirect
                                            for addr in record.direct + existingDirect {
                                                let trimmed = addr.trimmingCharacters(in: .whitespacesAndNewlines)
                                                if !trimmed.isEmpty, seen.insert(trimmed).inserted { merged.append(trimmed) }
                                            }
                                            return merged
                                        }()
                                        let mergedRouteKind: ConnectionRouteKind = {
                                            if priorDirect.contains(where: {
                                                let lower = $0.lowercased()
                                                return lower.hasPrefix("100.") || lower.hasPrefix("[fd7a:") || lower.hasPrefix("fd7a:") || lower.contains(".ts.net")
                                            }) {
                                                return .tailscaleDirect
                                            }
                                            if !priorDirect.isEmpty { return .directLAN }
                                            return ConnectionRouteKind(rawValue: record.routeKindRaw) ?? .penRelay
                                        }()
                                        let mergedHostAddress = priorDirect.first ?? record.hostAddress
                                        let mergedRecord = PersistedPairedMachineRecord(
                                            environmentID: record.environmentID,
                                            nodeID: record.nodeID,
                                            displayName: record.displayName,
                                            remoteNoisePubB64: record.remoteNoisePubB64,
                                            relays: record.relays,
                                            direct: priorDirect,
                                            hostAddress: mergedHostAddress,
                                            routeKindRaw: mergedRouteKind.rawValue,
                                            phoneKeyRef: record.phoneKeyRef
                                        )
                                        evictions.isNewMachine = self.pairedMachines[record.environmentID] == nil
                                        evictions.committedRecord = mergedRecord
                                        self.pairedMachines[record.environmentID] = mergedRecord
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
            let committed = evictions.committedRecord ?? record
            notePairing(committed, source: context.source)
            let evictedEnvIDs = evictions.evictedEnvIDs
            let evictedSockets = evictions.evictedSockets
            await waitForPendingPairingCancels()
            for oldSock in evictedSockets {
                bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
            }
            for oldEnv in evictedEnvIDs {
                frames.clearEnvironment(oldEnv)
            }
            // This computer may have removed the phone moments ago.
            await LiveRevokedMachinePurges.shared.wait(client: self, environmentID: committed.environmentID)
            let lostEarlierPairing = LiveRemovedMachines.shared.contains(client: self, environmentID: committed.environmentID)
            LiveRemovedMachines.shared.forget(client: self, environmentID: committed.environmentID)
            // Messages from an earlier pairing: Build 23 kept them, and the app can stop before a removal is done.
            if (evictions.isNewMachine && knowsSavedMachines) || lostEarlierPairing { discardOutbox(environmentID: committed.environmentID) }
            persistMachinesSnapshot()
            machineStore.saveActiveMachineID(committed.environmentID)
            lock.withLock { workspaceStateGeneration &+= 1 }
            makeHomeAfterPairing(committed.environmentID)
            try connectMachineSocket(committed, demand: .explicitDirect)
            notifyWorkspaceChangedCoalesced(urgent: true)
            let liveStatus = lock.withLock { connectionStatusByEnv[committed.environmentID] ?? .connecting }
            return committed.toMachineSummary(status: liveStatus, activeThreadCount: 0)

        case .pairingURI(_, _), .manualCode(_):
            throw GoatCoreError.invalidPairingInput(
                reason: "Scan or paste a GOAT Pen QR pairing link (`goat2://pair?pen=...`) to pair with a real host."
            )
        }
    }

    /// Pairing makes the new machine the active one. An older home that does not answer gives its place to it, because the failover
    /// would otherwise go on with that home or its standby and make one of them the active machine again. A home that is connected
    /// keeps its place and its socket, and so does a hub picked in Settings.
    private func makeHomeAfterPairing(_ id: String) {
        let overrides = machineStore.currentOverrides()
        if let home = socketGovernor.currentHomeEnvironmentID {
            let keepsHome = lock.withLock {
                func isUsable(_ hub: String) -> Bool { pairedMachines[hub] != nil && !revokedEnvIDs.contains(hub) && !overrides.isDisabled(hub) }
                return socketIDByEnv[home] != nil || overrides.selectedHubID.map { $0 != id && isUsable($0) } == true || !isUsable(id)
            }
            if keepsHome { return }
        }
        // The core promotes only a machine from its own list.
        syncHubFailoverCatalog(overrides: overrides)
        applyGovernorEvictions(socketGovernor.promoteStandbyHub(environmentID: id).evicted)
        bridge.syncSupervisorHomeHost(id)
    }
}

/// Machines removed in this run. A message being sent when its machine goes away can only be discarded once the send ends.
final class LiveRemovedMachines: @unchecked Sendable {
    static let shared = LiveRemovedMachines()
    private struct Key: Hashable { let client: ObjectIdentifier; let environmentID: String }
    private let lock = NSLock()
    private var removed: Set<Key> = []

    func note(client: LiveGoatCoreClient, environmentID: String) {
        lock.withLock { _ = removed.insert(Key(client: ObjectIdentifier(client), environmentID: environmentID)) }
    }

    func forget(client: LiveGoatCoreClient, environmentID: String) {
        lock.withLock { _ = removed.remove(Key(client: ObjectIdentifier(client), environmentID: environmentID)) }
    }

    func contains(client: LiveGoatCoreClient, environmentID: String) -> Bool {
        lock.withLock { removed.contains(Key(client: ObjectIdentifier(client), environmentID: environmentID)) }
    }
}

// MARK: - What a removed machine leaves on this phone (RN `environment-owned-data-cleanup.ts`)

extension LiveGoatCoreClient {
    /// Discards the unsent messages, drafts and thread copies of a machine that was removed here or that removed this phone,
    /// so that nothing old is sent or shown when it is paired again. Each part goes on when another one fails.
    func discardOwnedData(ofRemovedMachine id: String) async {
        LiveRemovedMachines.shared.note(client: self, environmentID: id)
        discardOutbox(environmentID: id)
        RefusedOfflineApprovalStore.shared.forget(environmentID: id)
        ComposerDraftStore.live.removeDrafts(environmentID: id)
        for task in NewTaskDraftStore.live.records where task.environmentId == id { NewTaskDraftStore.live.remove(task.draftId) }
        do {
            for draft in try listPersistedComposerDrafts() where draft.environmentID == id {
                _ = try clearPersistedComposerDraft(environmentID: id, scopeID: draft.scopeID)
            }
        } catch GoatCoreError.coreBindingNotAttached {
            // Only the Rust core keeps these drafts.
        } catch {
            GoatCoreLog.warning("Drafts of a removed machine could not be cleared env=\(id): \(error)")
        }
        removeThreadCopies(environmentID: id)
        do { try ThreadWorkLocallyJournal.shared.discardStarts(environmentID: id) } catch {
            GoatCoreLog.warning("Local starts of a removed machine could not be cleared env=\(id): \(error)")
        }
        await FileDraftStore.shared.removeDrafts(environmentID: id)
        // An unread list of saved machines would read as "every other machine is gone" and take their messages too.
        guard !hasPendingHydrationRetry else { return }
        let paired = lock.withLock { Set(pairedMachines.keys) }.subtracting([id])
        await MainActor.run {
            let outbox = GoatBotOutbox.shared
            outbox.attach(self)
            // The outbox deletes for machines it has seen paired, and it may not have looked since this one was.
            outbox.keepOnly(paired: paired.union([id]))
            outbox.keepOnly(paired: paired)
        }
    }

    /// Deletes every queued message and approval of a machine. The Rust core refuses this for one that is being sent;
    /// `drainPendingOutbox` calls again when that send has ended.
    func discardOutbox(environmentID envID: String) {
        LiveOutboxRetryTimers.shared.cancel(client: self, environmentID: envID)
        let journal = UploadingSendJournal.shared
        journal.discard(environmentID: envID)
        let records: [NativeOutboxEntryRecord]
        do { records = try bridge.listOutbox(environmentID: envID, scopeID: "") }
        catch { GoatCoreLog.warning("Outbox of a removed machine could not be read env=\(envID): \(error)"); return }
        for record in records {
            do {
                _ = try bridge.cancelOutbox(entryID: record.entryID)
                Self.removeLocalOutboxAttachmentPaths(for: record.entryID)
                journal.finish(record.entryID)
            } catch {
                GoatCoreLog.info("Queued message of a removed machine is still being sent entry=\(record.entryID)")
            }
        }
        lock.withLock {
            outboxScopeByEntryID = outboxScopeByEntryID.filter { $0.value.environmentID != envID }
            newThreadEnqueuedByMessageID = newThreadEnqueuedByMessageID.filter { $0.value.environmentId != envID }
            outboxEmptyConfirmedEnvs.remove(envID)
            outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
        }
        if !records.isEmpty { notifyPendingOutboxChanged(environmentID: envID) }
    }

    /// Deletes the saved conversations and thread rows of one machine. `clear_machine_cache` would also drop the card
    /// cursor of every other machine and keep it off until `card_sync_restarted`, so only this machine's rows go here.
    private func removeThreadCopies(environmentID envID: String) {
        #if canImport(GoatClientCore)
        guard let native = bridge as? UniFFINativeClientBridge else { return }
        // Ids may hold colons, so a scope belongs to the longest machine id it starts with.
        let longerIDs = lock.withLock { machineOrder.filter { $0.hasPrefix("\(envID):") } }
        do {
            let conversations = native.conversationCache, generation = conversations.generation()
            let scopes = try conversations.listScopes(generation: generation, kind: .required).filter { scope in
                scope.hasPrefix("\(envID):") && !longerIDs.contains { scope.hasPrefix("\($0):") }
            }
            for start in stride(from: 0, to: scopes.count, by: 256) {
                _ = try conversations.writeBatch(
                    generation: generation, kind: .essential,
                    ops: scopes[start..<min(start + 256, scopes.count)].map { .removeScope(scope: $0) }
                )
            }
            _ = try conversations.clearShellMachine(generation: generation, kind: .essential, machineId: envID)
            let shell = native.shellCache
            _ = try shell.cardsSyncEnvironment(
                generation: shell.generation(), class: .essential, environmentId: envID, kindFilter: nil, cards: []
            )
        } catch {
            GoatCoreLog.warning("Saved threads of a removed machine could not be deleted env=\(envID): \(error)")
        }
        #endif
    }
}
