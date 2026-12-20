import Foundation

/// Structured RPC refusal carrying the host's canonical `CommandError.reason` alongside its message
/// so live-view and workspace callers can classify refusals without relying on free-text matching.
struct LiveStructuredRPCError: Error, LocalizedError, Sendable {
    let reason: String
    let message: String

    var errorDescription: String? { message }
}

/// Transport, RPC continuation lifecycle, zero-ping-pong wake/drain loop, and snapshot helpers
/// for `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    func performCanonicalRPCWithStructuredError(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String? = nil,
        timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs,
        expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs,
            expectedSocketID: expectedSocketID,
            preserveStructuredReason: true
        )
    }

    func performCanonicalRPC(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String? = nil,
        timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs,
        expectedSocketID: String? = nil
    ) async throws -> String? {
        try await performCanonicalRPCInternal(
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs,
            expectedSocketID: expectedSocketID,
            preserveStructuredReason: false
        )
    }

    private func performCanonicalRPCInternal(
        environmentID: String,
        method: String,
        paramsJSON: String,
        clientRequestID: String?,
        timeoutMs: UInt64,
        expectedSocketID: String?,
        preserveStructuredReason: Bool
    ) async throws -> String? {
        let socketID = try requireAttachedSocket(for: environmentID)
        if let expectedSocketID, socketID != expectedSocketID {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        let requestID = try bridge.sendRpcRequest(
            socketID: socketID,
            environmentID: environmentID,
            method: method,
            paramsJSON: paramsJSON,
            clientRequestID: clientRequestID,
            timeoutMs: timeoutMs
        )

        let timeoutTask = Task { [weak self] in
            do {
                try await Task.sleep(nanoseconds: timeoutMs * 1_000_000)
            } catch {
                // Task cancelled on normal completion: exit cleanly without touching pending/early caches.
                return
            }
            self?.bridge.cancelRpcRequest(requestID: requestID)
            self?.resolvePendingRPCOnly(
                requestID: requestID,
                result: .failure(GoatCoreError.rpcFailure(message: "RPC '\(method)' timed out after \(timeoutMs)ms."))
            )
        }
        defer { timeoutTask.cancel() }

        do {
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { continuation in
                    enum RegistrationAction {
                        case immediate(Result<String?, any Error>)
                        case registered
                    }
                    let action: RegistrationAction = lock.withLock {
                        if let early = earlyRPCResponses.removeValue(forKey: requestID) {
                            earlyRPCOrder.removeAll { $0 == requestID }
                            return .immediate(early)
                        }
                        if Task.isCancelled {
                            return .immediate(.failure(CancellationError()))
                        }
                        // Guard against disconnect racing between `sendRpcRequest` and registration.
                        guard socketIDByEnv[environmentID] == socketID else {
                            return .immediate(.failure(GoatCoreError.environmentOffline(environmentID: environmentID)))
                        }
                        pendingRPCs[requestID] = (environmentID: environmentID, continuation: continuation)
                        return .registered
                    }
                    if case .immediate(let result) = action {
                        continuation.resume(with: result)
                    }
                }
            } onCancel: { [weak self] in
                self?.bridge.cancelRpcRequest(requestID: requestID)
                self?.resolvePendingRPCOnly(requestID: requestID, result: .failure(CancellationError()))
            }
        } catch let err as LiveStructuredRPCError where !preserveStructuredReason {
            throw GoatCoreError.rpcFailure(message: err.message)
        }
    }

    func sendFireAndForgetFrame(environmentID: String, frameJSON: String) throws {
        let socketID = try requireAttachedSocket(for: environmentID)
        try bridge.sendRawText(socketID: socketID, text: frameJSON)
    }

    func requireAttachedSocket(for environmentID: String) throws -> String {
        // Strict host isolation: NEVER fall back to another connected machine.
        guard let socketID = lock.withLock({ socketIDByEnv[environmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        return socketID
    }

    func connectMachineSocket(_ machine: PersistedPairedMachineRecord) throws {
        frames.catalog.recordLocalNodeID(machine.nodeID, forTransport: machine.environmentID)
        frames.memory.clear(machine.environmentID)
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(
            for: machine,
            bridge: bridge,
            store: machineStore
        )
        let gen = lock.withLock { () -> UInt64 in
            let next = (socketGenerationByEnv[machine.environmentID] ?? 0) + 1
            socketGenerationByEnv[machine.environmentID] = next
            return next
        }
        let req = LiveGoatCoreClientPairing.openSocketRequest(
            for: machine,
            generation: gen,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            compiledRelays: bridge.compiledRelays()
        )
        let replacedPendingSocket = lock.withLock { () -> String? in
            reconnectWorkItemByEnv.removeValue(forKey: machine.environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: machine.environmentID)
            let previousPending = pendingSocketIDByEnv[machine.environmentID]
            pendingSocketIDByEnv[machine.environmentID] = req.socketID
            connectionStatusByEnv[machine.environmentID] = .connecting
            subscribedThreadsByEnv.removeValue(forKey: machine.environmentID)
            return previousPending == req.socketID ? nil : previousPending
        }
        if let replacedPendingSocket {
            bridge.closeManagedSocket(socketID: replacedPendingSocket, reason: "superseded-pending")
        }
        do {
            try bridge.openManagedSocket(environmentID: machine.environmentID, request: req)
        } catch {
            let shouldRetry = lock.withLock { () -> Bool in
                if pendingSocketIDByEnv[machine.environmentID] == req.socketID {
                    pendingSocketIDByEnv.removeValue(forKey: machine.environmentID)
                }
                connectionStatusByEnv[machine.environmentID] = .offline
                return pairedMachines[machine.environmentID] != nil && !revokedEnvIDs.contains(machine.environmentID)
            }
            notifyWorkspaceChanged()
            if shouldRetry {
                scheduleReconnectBackoff(for: machine.environmentID)
            }
            throw error
        }
    }

    func emitInitialHostSubscriptions(environmentID: String, socketID: String) {
        for topic in ["subscribe_cards", "subscribe_projects", "subscribe_providers", "subscribe_inbox", "subscribe_fleet", "subscribe_fleet_summary", "subscribe_host_status", "subscribe_settings"] {
            // RN `connection.ts:176`: `subscribe_cards` must include `includeRemote: true` so relayed
            // remote-machine cards stream live (older hosts ignore it and still serve local cards).
            let paramsJSON: String? = (topic == "subscribe_cards")
                ? LiveGoatCoreClientProjections.encodeJSON(["includeRemote": true])
                : nil
            try? bridge.subscribeTopic(
                socketID: socketID,
                environmentID: environmentID,
                topic: topic,
                paramsJSON: paramsJSON,
                cursor: nil
            )
        }
        sendCurrentClientPresence(socketID: socketID)
    }

    func notifyWorkspaceChanged() {
        let shouldPostNow = lock.withLock { () -> Bool in
            if drainBatchActive {
                drainPendingWorkspaceNotification = true
                return false
            }
            perfWorkspaceNotificationCount &+= 1
            return true
        }
        if shouldPostNow {
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        }
    }

    func notifyTerminalsChanged() {
        let shouldPostNow = lock.withLock { () -> Bool in
            if drainBatchActive {
                drainPendingTerminalsNotification = true
                return false
            }
            return true
        }
        if shouldPostNow {
            NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
        }
    }

    func invalidateOutboxEmptyCache(for environmentID: String?) {
        lock.withLock {
            if let environmentID, !environmentID.isEmpty {
                outboxEmptyConfirmedEnvs.remove(environmentID)
                outboxGenerationByEnv[environmentID] = (outboxGenerationByEnv[environmentID] ?? 0) &+ 1
            } else {
                outboxEmptyConfirmedEnvs.removeAll()
                let allKeys = Set(machineOrder).union(outboxGenerationByEnv.keys)
                for envID in allKeys {
                    outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
                }
            }
        }
    }

    /// Releases bounded volatile caches under memory pressure or user "Clear volatile cache".
    func trimVolatileCaches() {
        lock.withLock {
            cachedDiffRefsByKey.removeAll()
            cachedDiffFileMetaByKey.removeAll()
            cachedReviewCommentsList.removeAll()
            uploadedAttachmentPreviewsByKey.removeAll()
            uploadedAttachmentPreviewOrder.removeAll()
            uploadedAttachmentPreviewTotalBytes = 0
            if cachedPullRequests.count > 64 {
                cachedPullRequests.removeAll()
            }
            if composerConfigByScopedThread.count > 64 {
                composerConfigByScopedThread.removeAll()
            }
            if maxSeqByScopedThread.count > 128 {
                maxSeqByScopedThread.removeAll()
            }
            if uploadedAttachmentsByKey.count > 64 {
                uploadedAttachmentsByKey.removeAll()
            }
            outboxEmptyConfirmedEnvs.removeAll()
            let allKeys = Set(machineOrder).union(outboxGenerationByEnv.keys)
            for envID in allKeys {
                outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            }
        }
        fileTreeCache.trimMemory()
        historyPages.clearAll()
        frames.clearParsedBotCaches()
    }

    func notifyThreadChanged(
        environmentID: String,
        rawThreadID: String,
        deltaItemID: String? = nil,
        deltaOffsetUTF16: UInt64? = nil,
        deltaText: String? = nil,
        deltaIsFinal: Bool? = nil,
        deltaRevision: UInt64? = nil
    ) {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        var userInfo: [AnyHashable: Any] = [
            "threadId": scoped,
            "rawThreadId": rawThreadID,
            "environmentId": environmentID,
        ]
        if let deltaItemID { userInfo["deltaItemId"] = deltaItemID }
        if let deltaOffsetUTF16 { userInfo["deltaOffsetUtf16"] = deltaOffsetUTF16 }
        if let deltaText { userInfo["deltaText"] = deltaText }
        if let deltaIsFinal { userInfo["deltaIsFinal"] = deltaIsFinal }
        if let deltaRevision { userInfo["deltaRevision"] = deltaRevision }
        NotificationCenter.default.post(
            name: .goatLiveThreadDidChange,
            object: nil,
            userInfo: userInfo
        )
    }

    func handlePhoneHelloConnected(environmentID: String, socketID: String) {
        let becameConnected = lock.withLock { () -> String? in
            let resolvedSocket = socketID.isEmpty ? (socketIDByEnv[environmentID] ?? pendingSocketIDByEnv[environmentID]) : socketID
            guard let resolvedSocket, !resolvedSocket.isEmpty else {
                connectionStatusByEnv[environmentID] = .online
                return nil
            }
            if pendingSocketIDByEnv[environmentID] == resolvedSocket {
                pendingSocketIDByEnv.removeValue(forKey: environmentID)
            }
            let previous = socketIDByEnv[environmentID]
            socketIDByEnv[environmentID] = resolvedSocket
            connectionStatusByEnv[environmentID] = .online
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            if previous != resolvedSocket {
                subscribedThreadsByEnv.removeValue(forKey: environmentID)
                return resolvedSocket
            }
            return nil
        }
        if let sock = becameConnected {
            emitInitialHostSubscriptions(environmentID: environmentID, socketID: sock)
            resubscribeFocusedThreadIfNeeded(environmentID: environmentID)
            refreshBotsAsync(environmentID: environmentID)
        }
    }

    private func refreshBotsAsync(environmentID: String) {
        let gen = lock.withLock { () -> UInt64 in
            let next = (botsCacheGenerationByEnv[environmentID] ?? 0) &+ 1
            botsCacheGenerationByEnv[environmentID] = next
            return next
        }
        Task { [weak self] in
            guard let self else { return }
            if let raw = try? await self.performCanonicalRPC(
                environmentID: environmentID,
                method: "list_bots",
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString
            ) {
                let applied = self.lock.withLock { () -> Bool in
                    guard self.botsCacheGenerationByEnv[environmentID] == gen else { return false }
                    self.cachedBotsRawJSONByEnv[environmentID] = raw
                    return true
                }
                if applied {
                    self.notifyWorkspaceChanged()
                }
            }
        }
    }

    func resubscribeFocusedThreadIfNeeded(environmentID: String) {
        let focused: (envID: String, rawThreadID: String)? = surfaceLock.withLock {
            guard case .thread(let envID, let rawThreadID) = focusedThreadSurface,
                  !rawThreadID.isEmpty else {
                return nil
            }
            return (envID, rawThreadID)
        }
        guard let focused else { return }
        if let target = try? resolveReadPageTarget(
            threadID: HostScopedThreadID.format(environmentID: focused.envID, threadID: focused.rawThreadID),
            machineID: focused.envID
        ) {
            // Fleet-relayed remote threads carry peer nodeId in `focused.envID` while their Pen socket
            // rides on `target.transportEnvironmentID` (the hub). Match on the transport environment!
            guard target.transportEnvironmentID == environmentID else { return }
            ensureThreadSubscribed(
                environmentID: target.transportEnvironmentID,
                rawThreadID: target.wireThreadID,
                remoteMachineWire: target.remoteMachineWire
            )
            let notifyEnv = (target.remoteMachineWire?["nodeId"] as? String)
                .flatMap { $0.isEmpty ? nil : $0 } ?? focused.envID
            notifyThreadChanged(environmentID: notifyEnv, rawThreadID: target.wireThreadID)
        } else {
            guard focused.envID == environmentID else { return }
            ensureThreadSubscribed(environmentID: focused.envID, rawThreadID: focused.rawThreadID)
            notifyThreadChanged(environmentID: focused.envID, rawThreadID: focused.rawThreadID)
        }
    }

    func ensureThreadSubscribed(
        environmentID: String,
        rawThreadID: String,
        remoteMachineWire: [String: Any]? = nil
    ) {
        let subscriptionKey: String = {
            if let nodeID = remoteMachineWire?["nodeId"] as? String, !nodeID.isEmpty {
                return "\(nodeID)::\(rawThreadID)"
            }
            return rawThreadID
        }()
        let socketID: String? = lock.withLock {
            guard let sock = socketIDByEnv[environmentID] else { return nil }
            var set = subscribedThreadsByEnv[environmentID] ?? []
            guard set.insert(subscriptionKey).inserted else { return nil }
            subscribedThreadsByEnv[environmentID] = set
            return sock
        }
        if let socketID {
            var payload: [String: Any] = ["threadId": rawThreadID]
            if let remoteMachineWire {
                payload["machine"] = remoteMachineWire
            }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            try? bridge.subscribeTopic(
                socketID: socketID,
                environmentID: environmentID,
                topic: "subscribe_thread",
                paramsJSON: params,
                cursor: nil
            )
        }
    }

    func scheduleDrain() {
        let shouldStart = lock.withLock { () -> Bool in
            drainPending = true
            guard !isDraining else { return false }
            isDraining = true
            return true
        }
        guard shouldStart else { return }
        drainQueue.async { [weak self] in
            self?.runDrainLoop()
        }
    }

    /// Waits for all queued wake/drain work currently scheduled on `drainQueue` to finish (used by deterministic tests).
    func waitForDrainIdle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            drainQueue.async {
                continuation.resume()
            }
        }
    }

    private func runDrainLoop() {
        while true {
            lock.withLock {
                drainPending = false
                drainBatchActive = true
                drainPendingWorkspaceNotification = false
                drainPendingTerminalsNotification = false
            }
            var remainingMore = false
            for _ in 0..<Self.maxDrainBatchesPerPass {
                let batch = bridge.drainChanges(maxItems: 64)
                for change in batch.changes {
                    handleChange(change)
                }
                remainingMore = batch.hasMore
                if !remainingMore { break }
            }
            let (shouldPostWorkspace, shouldPostTerminals, keepGoing) = lock.withLock { () -> (Bool, Bool, Bool) in
                drainBatchActive = false
                let postWorkspace = drainPendingWorkspaceNotification
                let postTerminals = drainPendingTerminalsNotification
                drainPendingWorkspaceNotification = false
                drainPendingTerminalsNotification = false
                if postWorkspace {
                    perfWorkspaceNotificationCount &+= 1
                }
                if remainingMore {
                    drainPending = true
                }
                if drainPending { return (postWorkspace, postTerminals, true) }
                isDraining = false
                return (postWorkspace, postTerminals, false)
            }
            if shouldPostWorkspace {
                NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            }
            if shouldPostTerminals {
                NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
            }
            if !keepGoing { return }
        }
    }

    private func handleChange(_ change: NativeClientChange) {
        switch change {
        case .rpcResponseReceived(_, let requestID, let ok, let resultJSON, let errorCode, let errorMessage):
            if ok {
                deliverRPCResponse(requestID: requestID, result: .success(resultJSON))
            } else {
                let message = errorMessage ?? "Host RPC failed."
                let trimmedCode = errorCode?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let structuredReason: String? = (!trimmedCode.isEmpty && Int(trimmedCode) == nil) ? trimmedCode : nil
                if let structuredReason {
                    deliverRPCResponse(
                        requestID: requestID,
                        result: .failure(LiveStructuredRPCError(reason: structuredReason, message: message))
                    )
                } else {
                    deliverRPCResponse(
                        requestID: requestID,
                        result: .failure(GoatCoreError.rpcFailure(message: message))
                    )
                }
            }
        case .socketStateChanged(let envID, let socketID, let state, let detail):
            let lower = state.lowercased()
            if lower == "connected" || lower == "open" {
                let becameConnected = lock.withLock { () -> Bool in
                    if pendingSocketIDByEnv[envID] == socketID {
                        pendingSocketIDByEnv.removeValue(forKey: envID)
                    }
                    let previous = socketIDByEnv[envID]
                    socketIDByEnv[envID] = socketID
                    connectionStatusByEnv[envID] = .online
                    reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                    reconnectTokenByEnv.removeValue(forKey: envID)
                    reconnectAttemptByEnv.removeValue(forKey: envID)
                    revokedEnvIDs.remove(envID)
                    if previous != socketID {
                        subscribedThreadsByEnv.removeValue(forKey: envID)
                        return true
                    }
                    return false
                }
                if becameConnected {
                    emitInitialHostSubscriptions(environmentID: envID, socketID: socketID)
                    resubscribeFocusedThreadIfNeeded(environmentID: envID)
                    refreshBotsAsync(environmentID: envID)
                }
                notifyWorkspaceChanged()
            } else {
                let isRevoked = (detail ?? "").contains("4401")
                let (wasActive, wasPending, shouldRetry) = lock.withLock { () -> (Bool, Bool, Bool) in
                    let activeMatch = (socketIDByEnv[envID] == socketID || socketID.isEmpty)
                    let pendingMatch = (pendingSocketIDByEnv[envID] == socketID)
                    if pendingMatch {
                        pendingSocketIDByEnv.removeValue(forKey: envID)
                    }
                    if activeMatch {
                        socketIDByEnv.removeValue(forKey: envID)
                        subscribedThreadsByEnv.removeValue(forKey: envID)
                    }
                    guard activeMatch || pendingMatch else {
                        return (false, false, false)
                    }
                    connectionStatusByEnv[envID] = isRevoked ? .authExpired : .offline
                    if isRevoked {
                        revokedEnvIDs.insert(envID)
                        reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                        reconnectTokenByEnv.removeValue(forKey: envID)
                        reconnectAttemptByEnv.removeValue(forKey: envID)
                        return (activeMatch, pendingMatch, false)
                    }
                    return (activeMatch, pendingMatch, pairedMachines[envID] != nil)
                }
                if wasActive {
                    presenceAndPush.clearSocket(socketID)
                    frames.memory.clear(envID, socketID: socketID)
                    frames.livePreview.handleDisconnected(environmentID: envID)
                    frames.botSettings.cancelHostStatusWaiters(for: envID)
                    frames.catalog.clearPoolOwner(for: envID)
                    pruneStaleRemotePoolBots()
                    failPendingRPCs(for: envID, error: GoatCoreError.environmentOffline(environmentID: envID))
                }
                if wasActive || wasPending {
                    notifyWorkspaceChanged()
                    if shouldRetry {
                        scheduleReconnectBackoff(for: envID)
                    }
                }
            }
        case .threadDeltaAvailable(let envID, let threadID, let revision, let itemID, let offsetUTF16, let text, let isFinal):
            notifyThreadChanged(
                environmentID: envID,
                rawThreadID: threadID,
                deltaItemID: itemID,
                deltaOffsetUTF16: offsetUTF16,
                deltaText: text,
                deltaIsFinal: isFinal,
                deltaRevision: revision
            )
        case .outboxChanged(let envID, let clientRequestID):
            invalidateOutboxEmptyCache(for: envID.isEmpty ? nil : envID)
            if !clientRequestID.isEmpty {
                try? bridge.ackOutboxDelivered(clientRequestID: clientRequestID)
            }
        case .workspaceSnapshotChanged, .inboxSummaryUpdated:
            notifyWorkspaceChanged()
        case .hostFrameText, .unknown:
            break
        }
    }

    /// Delivers a real Rust drain response, caching into bounded `earlyRPCResponses` if it arrived pre-registration.
    func deliverRPCResponse(requestID: String, result: Result<String?, any Error>) {
        let continuation: CheckedContinuation<String?, any Error>? = lock.withLock {
            if let entry = pendingRPCs.removeValue(forKey: requestID) {
                return entry.continuation
            }
            if earlyRPCResponses[requestID] == nil {
                earlyRPCOrder.append(requestID)
                if earlyRPCOrder.count > Self.maxEarlyResponses, let oldest = earlyRPCOrder.first {
                    earlyRPCOrder.removeFirst()
                    earlyRPCResponses.removeValue(forKey: oldest)
                }
            }
            earlyRPCResponses[requestID] = result
            return nil
        }
        continuation?.resume(with: result)
    }

    /// Resolves an in-flight pending RPC on timeout or cancellation ONLY (never pollutes `earlyRPCResponses`).
    func resolvePendingRPCOnly(requestID: String, result: Result<String?, any Error>) {
        let continuation: CheckedContinuation<String?, any Error>? = lock.withLock {
            pendingRPCs.removeValue(forKey: requestID)?.continuation
        }
        continuation?.resume(with: result)
    }

    func failPendingRPCs(for environmentID: String, error: any Error) {
        let toFail: [CheckedContinuation<String?, any Error>] = lock.withLock {
            var matched: [CheckedContinuation<String?, any Error>] = []
            for (reqID, entry) in pendingRPCs where entry.environmentID == environmentID {
                matched.append(entry.continuation)
                pendingRPCs.removeValue(forKey: reqID)
            }
            return matched
        }
        for cont in toFail {
            cont.resume(throwing: error)
        }
    }

    func resolveEnvironmentID(explicit: String?) throws -> String {
        if let explicit, !explicit.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return explicit.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if let pairedActive = lock.withLock({ () -> String? in
            if let active = activeMachineID, pairedMachines[active] != nil {
                return active
            }
            return machineOrder.first
        }) {
            return pairedActive
        }
        throw GoatCoreError.environmentOffline(environmentID: "none")
    }

    func resolveEnvironmentAndThread(scopedOrRawThreadID: String?) throws -> (environmentID: String, threadID: String) {
        if let value = scopedOrRawThreadID, let parsed = HostScopedThreadID.parse(value) {
            return (parsed.environmentID, parsed.threadID)
        }
        let envID = try resolveEnvironmentID(explicit: nil)
        let raw = scopedOrRawThreadID.map(HostScopedThreadID.rawThreadID(from:)) ?? ""
        return (envID, raw)
    }

    func resolveDecisionTarget(decisionID: String) throws -> (environmentID: String, threadID: String) {
        if let meta = frames.inboxResolutionMeta(for: decisionID), !meta.threadID.isEmpty {
            return (meta.environmentID, meta.threadID)
        }
        if let target = frames.threadRequestTarget(for: decisionID) {
            return target
        }
        if let parsed = HostScopedThreadID.parse(decisionID) {
            return (parsed.environmentID, parsed.threadID)
        }
        if let items = try? bridge.listActivityItems(environmentID: nil),
           let match = items.first(where: { $0.id == decisionID || $0.threadID == decisionID }) {
            return (match.environmentID, match.threadID)
        }
        throw GoatCoreError.rpcFailure(message: "Unable to resolve host thread for inbox item '\(decisionID)'.")
    }

    func fetchThreadSummary(
        environmentID: String,
        rawThreadID: String,
        fallbackPinned: Bool?,
        fallbackArchived: Bool?
    ) async throws -> ThreadSummary {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        if let live = frames.liveThreads(environmentID: environmentID).first(where: { $0.id == scoped }) {
            return live.copying(
                isPinned: fallbackPinned ?? live.isPinned,
                isArchived: fallbackArchived ?? live.isArchived
            )
        }
        let cards = (try? bridge.queryShellCards(environmentID: environmentID, limit: 200)) ?? []
        if let card = cards.first(where: { $0.threadID == rawThreadID }) {
            let base = LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            return ThreadSummary(
                id: base.id, title: base.title, projectName: base.projectName, machineName: base.machineName,
                previewText: base.previewText, runState: base.runState,
                unreadCount: base.unreadCount, isPinned: fallbackPinned ?? base.isPinned,
                isArchived: fallbackArchived ?? base.isArchived, isOwnedAgent: base.isOwnedAgent, machineID: base.machineID,
                status: base.status, projectID: base.projectID, projectTitle: base.projectTitle,
                projectWorkspaceRoot: base.projectWorkspaceRoot, updatedAt: base.updatedAt
            )
        }
        return ThreadSummary(
            id: scoped,
            title: rawThreadID, projectName: "", machineName: machineDisplayName(for: environmentID),
            previewText: "", runState: .idle, unreadCount: 0,
            isPinned: fallbackPinned ?? false, isArchived: fallbackArchived ?? false, isOwnedAgent: true, machineID: environmentID,
            status: .ready
        )
    }

    func buildWorkspaceSnapshot(
        shellCards: [NativeShellCardRecord]? = nil
    ) -> WorkspaceSnapshot {
        let liveThreads = frames.liveThreads()
        let threads: [ThreadSummary]
        if !liveThreads.isEmpty {
            threads = liveThreads
        } else {
            let fallbackCards: [NativeShellCardRecord]
            if let provided = shellCards {
                fallbackCards = provided
            } else {
                lock.withLock { perfShellCardsQueryCount &+= 1 }
                fallbackCards = (try? bridge.queryShellCards(environmentID: nil, limit: 200)) ?? []
            }
            threads = fallbackCards.map { card in
                LiveGoatCoreClientProjections.projectThreadSummary(from: card, machineNameLookup: machineDisplayName(for:))
            }
        }
        // #6664: Inbox is fed strictly by authoritative live `HostFrame::Inbox` frames
        // (zero activity-feed fallback, so running/unread-done/snoozed activities never leak
        // into the Inbox tab or turn the online machine pill dot orange).
        let inbox: [InboxDecisionItem] = frames.liveInboxItems()
        let threadCountByMachine: [String: Int] = threads.reduce(into: [:]) { counts, thread in
            counts[thread.machineID, default: 0] += 1
        }
        let (pairedRecords, connectedEnvs, activeID, envOrder, rawBotsByEnv, remotePoolBots, anyPairedOffline) = lock.withLock {
            () -> ([(record: PersistedPairedMachineRecord, status: MachineConnectionStatus, isLive: Bool)], Set<String>, String?, [String], [String: String], [(hubNodeID: String, rawJSON: String)], Bool) in
            var connected = Set<String>()
            var records: [(PersistedPairedMachineRecord, MachineConnectionStatus, Bool)] = []
            records.reserveCapacity(machineOrder.count)
            var offlineFound = false
            for envID in machineOrder {
                guard let rec = pairedMachines[envID] else { continue }
                let status = connectionStatusByEnv[envID] ?? .offline
                let isLiveMachine = (status == .online && socketIDByEnv[envID] != nil)
                if isLiveMachine {
                    connected.insert(envID)
                } else {
                    offlineFound = true
                }
                records.append((rec, status, isLiveMachine))
            }
            let activeRemoteHubIDs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard connected.contains(envID),
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            let remoteBots = cachedRemotePoolBotsByHub
                .filter { activeRemoteHubIDs.contains($0.key) }
                .sorted { $0.key < $1.key }
                .map { (hubNodeID: $0.key, rawJSON: $0.value.rawJSON) }
            return (records, connected, activeMachineID, machineOrder, cachedBotsRawJSONByEnv, remoteBots, offlineFound)
        }
        let rawFleetPeers = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs)
        let anyFleetOffline = rawFleetPeers.contains { peer in
            guard !peer.isHidden else { return false }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            return !(transportOnline && peer.isEnabled && peer.isOnline)
        }
        // R7-06: cached per-machine waiting/running counts from Rust `shell_summary` apply strictly
        // to non-live machines (`useFleetMachines.ts:317-366`), so skip the FFI query when all machines are online.
        let cachedCountsByMachine: [String: NativeShellMachineCountRecord]
        if anyPairedOffline || anyFleetOffline {
            lock.withLock { perfShellSummaryQueryCount &+= 1 }
            cachedCountsByMachine = Dictionary(
                (bridge.shellSummary()?.machines ?? []).map { ($0.machineID, $0) },
                uniquingKeysWith: { first, _ in first }
            )
        } else {
            cachedCountsByMachine = [:]
        }
        var seenFleetNodeIDs = Set<String>()
        var pairedMachinesList: [MachineSummary] = []
        pairedMachinesList.reserveCapacity(pairedRecords.count)
        for entry in pairedRecords {
            let rec = entry.record
            seenFleetNodeIDs.insert(rec.environmentID)
            seenFleetNodeIDs.insert(rec.nodeID)
            let count = threadCountByMachine[rec.environmentID] ?? 0
            let cached = entry.isLive ? nil : (cachedCountsByMachine[rec.environmentID] ?? cachedCountsByMachine[rec.nodeID])
            pairedMachinesList.append(
                rec.toMachineSummary(
                    status: entry.status,
                    activeThreadCount: count,
                    waitingCount: cached.map { Int($0.needsYouCards) },
                    runningCount: cached.map { Int($0.runningCards) }
                )
            )
        }
        let fleetMachines: [MachineSummary] = rawFleetPeers.compactMap { peer -> MachineSummary? in
            guard !peer.isHidden, seenFleetNodeIDs.insert(peer.nodeID).inserted else { return nil }
            let transportOnline = connectedEnvs.contains(peer.transportEnvironmentID)
            let peerStatus: MachineConnectionStatus = (transportOnline && peer.isEnabled && peer.isOnline) ? .online : .offline
            let threadCount = threadCountByMachine[peer.nodeID] ?? 0
            let cached = (peerStatus == .online) ? nil : cachedCountsByMachine[peer.nodeID]
            let hubName = machineDisplayName(for: peer.transportEnvironmentID)
            let address = peer.hostAddress.isEmpty ? (peer.isHub ? "Hub" : "via \(hubName)") : peer.hostAddress
            return MachineSummary(
                id: peer.nodeID,
                name: peer.label,
                transportLabel: peer.routeKind.rawValue,
                status: peerStatus,
                activeThreadCount: max(threadCount, peer.activeThreadCount ?? 0),
                routeKind: peer.routeKind,
                hostAddress: address,
                waitingCount: peer.waitingCount ?? cached.map { Int($0.needsYouCards) },
                runningCount: peer.runningCount ?? cached.map { Int($0.runningCards) }
            )
        }
        let machines = pairedMachinesList + fleetMachines
        let activeMachine = activeID.flatMap { id in machines.first(where: { $0.id == id }) } ?? machines.first
        let bots = projectWorkspaceBots(
            envOrder: envOrder,
            rawBotsByEnv: rawBotsByEnv,
            remotePoolBots: remotePoolBots,
            inbox: inbox
        )
        return WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: activeMachine, machines: machines, bots: bots,
            threads: threads, inboxItems: inbox,
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(threadCount: threads.count, machineCount: machines.count)
        )
    }

    private func projectWorkspaceBots(
        envOrder: [String],
        rawBotsByEnv: [String: String],
        remotePoolBots: [(hubNodeID: String, rawJSON: String)],
        inbox: [InboxDecisionItem]
    ) -> [BotRosterItem] {
        // Single-pass O(N) cached lookup maps instead of O(M×N) per-machine thread scans & JSON re-parsing.
        let threadIndex = frames.liveThreadsIndexForBots()
        let nodeIDByEnv: [String: String] = lock.withLock {
            var map: [String: String] = [:]
            for envID in envOrder {
                if let nodeID = pairedMachines[envID]?.nodeID {
                    map[envID] = nodeID
                }
            }
            return map
        }
        var result: [BotRosterItem] = []
        var seenKeys = Set<String>()
        var coveredEnvs = Set<String>()
        var mainBotKeys = Set<String>()
        for envID in envOrder {
            let botSnap = frames.botSettings.snapshot(for: envID)
            let parsedProfiles: [ParsedBotProfile]
            if !botSnap.botsByID.isEmpty {
                parsedProfiles = frames.parsedBotProfiles(environmentID: envID, botsByID: botSnap.botsByID)
            } else if !botSnap.botsSnapshotReady, let rawJSON = rawBotsByEnv[envID] {
                parsedProfiles = frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: rawJSON)
            } else {
                parsedProfiles = []
            }
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(envID)::\(profile.id)")
            }
            let threadsByRaw = threadIndex.byMachineAndRaw[envID] ?? [:]
            let metadataByRaw = threadIndex.metadataByEnvAndRaw[envID] ?? [:]
            let envBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: envID,
                threadsByRawID: threadsByRaw,
                metadataByRawID: metadataByRaw,
                inboxItems: inbox
            )
            if !envBots.isEmpty {
                coveredEnvs.insert(envID)
                if let nodeID = nodeIDByEnv[envID] { coveredEnvs.insert(nodeID) }
            }
            for bot in envBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        for entry in remotePoolBots where !coveredEnvs.contains(entry.hubNodeID) {
            let parsedProfiles = frames.parsedBotBundle(bundleKey: "hub:\(entry.hubNodeID)", rawJSON: entry.rawJSON)
            guard !parsedProfiles.isEmpty else { continue }
            for profile in parsedProfiles where profile.isMain {
                mainBotKeys.insert("\(entry.hubNodeID)::\(profile.id)")
            }
            let hubThreads = threadIndex.byMachineAndRaw[entry.hubNodeID] ?? [:]
            let hubBots = LiveGoatCoreClientProjections.projectBots(
                parsed: parsedProfiles,
                environmentID: entry.hubNodeID,
                threadsByRawID: hubThreads,
                metadataByRawID: [:],
                inboxItems: inbox
            )
            for bot in hubBots where seenKeys.insert("\(bot.machineID)::\(bot.id)").inserted {
                result.append(bot)
            }
        }
        // Promote the main bot to index 0 across the combined multi-host roster so `BotsState`
        // (`BotRosterEntry.entries`) never misclassifies a member bot as `.main`.
        if let mainIdx = result.firstIndex(where: { mainBotKeys.contains("\($0.machineID)::\($0.id)") }), mainIdx > 0 {
            let mainBot = result.remove(at: mainIdx)
            result.insert(mainBot, at: 0)
        }
        return result
    }

    func pruneStaleRemotePoolBots() {
        lock.withLock {
            let activeHubs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard socketIDByEnv[envID] != nil,
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            cachedRemotePoolBotsByHub = cachedRemotePoolBotsByHub.filter { activeHubs.contains($0.key) }
        }
    }

    func hasRemotePoolHubBotsToFetch() -> Bool {
        lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                if owner.nodeID != envID, owner.nodeID != localNode,
                   !directOnlineNodes.contains(owner.nodeID),
                   cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey {
                    return true
                }
            }
            return false
        }
    }

    @discardableResult
    func fetchRemotePoolHubBotsIfNeeded() async -> Bool {
        pruneStaleRemotePoolBots()
        let candidates: [(transportEnvID: String, hubNodeID: String, hubLabel: String, revisionKey: String)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            var out: [(String, String, String, String)] = []
            var seenHubs = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                let revKey = owner.cacheRevisionKey
                guard owner.nodeID != envID, owner.nodeID != localNode,
                      !directOnlineNodes.contains(owner.nodeID),
                      cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey != revKey,
                      seenHubs.insert(owner.nodeID).inserted else { continue }
                let label = frames.catalog.fleetPeer(nodeID: owner.nodeID, connectedTransports: connected)?.label ?? owner.nodeID
                out.append((envID, owner.nodeID, label, revKey))
            }
            return out
        }
        var anyUpdated = false
        for candidate in candidates {
            let params = LiveGoatCoreClientProjections.encodeJSON([
                "machine": RemoteMachineWireTarget(nodeID: candidate.hubNodeID, name: candidate.hubLabel).wireObject,
            ])
            if let raw = try? await performCanonicalRPC(
                environmentID: candidate.transportEnvID,
                method: "list_bots",
                paramsJSON: params,
                clientRequestID: UUID().uuidString,
                timeoutMs: 3_000
            ) {
                let updated = lock.withLock { () -> Bool in
                    // Only commit if the transport is still online and names the same owner + revision.
                    guard socketIDByEnv[candidate.transportEnvID] != nil,
                          let currentOwner = frames.catalog.poolOwner(for: candidate.transportEnvID),
                          currentOwner.nodeID == candidate.hubNodeID,
                          currentOwner.cacheRevisionKey == candidate.revisionKey else { return false }
                    cachedRemotePoolBotsByHub[candidate.hubNodeID] = (revisionKey: candidate.revisionKey, rawJSON: raw)
                    return true
                }
                if updated { anyUpdated = true }
            }
        }
        return anyUpdated
    }

    func machineDisplayName(for environmentID: String) -> String {
        frames.hostLabel(for: environmentID) ?? lock.withLock { pairedMachines[environmentID]?.displayName } ?? environmentID
    }

    func persistMachinesSnapshot() {
        let snapshot = lock.withLock { machineOrder.compactMap { pairedMachines[$0] } }
        machineStore.savePairedMachines(snapshot)
    }

    func toggleReviewedDiffFileState(key: String) -> Bool {
        lock.withLock {
            if reviewedDiffKeys.contains(key) { reviewedDiffKeys.remove(key); return false }
            reviewedDiffKeys.insert(key); return true
        }
    }

    func rememberTerminalSessions(_ sessions: [TerminalSessionItem]) {
        lock.withLock {
            for s in sessions { cachedTerminals[s.sessionID] = s }
            if cachedTerminals.count > Self.maxCachedTerminals {
                let excess = cachedTerminals.count - Self.maxCachedTerminals
                for key in cachedTerminals.keys.prefix(excess) {
                    cachedTerminals.removeValue(forKey: key)
                }
            }
        }
    }

    func reconcileTerminalSessions(environmentID: String, rawThreadID: String, sessions: [TerminalSessionItem]) {
        lock.withLock {
            let incomingIDs = Set(sessions.map(\.sessionID))
            for (id, existing) in cachedTerminals
                where existing.environmentID == environmentID
                    && HostScopedThreadID.rawThreadID(from: existing.threadID) == rawThreadID
                    && !incomingIDs.contains(id) {
                cachedTerminals.removeValue(forKey: id)
            }
            for s in sessions {
                cachedTerminals[s.sessionID] = s
            }
        }
    }

    func updateCachedTerminalStatus(
        environmentID: String,
        sessionID: String,
        status: TerminalStatus,
        exitCode: Int?
    ) {
        lock.withLock {
            guard let existing = cachedTerminals[sessionID] else { return }
            let resolvedExitCode: Int? = (status == .running || status == .starting)
                ? nil
                : (exitCode ?? existing.exitCode)
            cachedTerminals[sessionID] = TerminalSessionItem(
                sessionID: existing.sessionID,
                environmentID: existing.environmentID.isEmpty ? environmentID : existing.environmentID,
                threadID: existing.threadID,
                cwd: existing.cwd,
                status: status,
                exitCode: resolvedExitCode,
                dimensions: existing.dimensions,
                metadata: existing.metadata,
                reconnectGeneration: existing.reconnectGeneration,
                cursor: existing.cursor,
                outputLines: existing.outputLines
            )
        }
    }

    func clearCachedTerminals(environmentID: String) {
        lock.withLock {
            cachedTerminals = cachedTerminals.filter { $0.value.environmentID != environmentID }
        }
    }

    func connectedEnvironmentIDs() -> [String] {
        lock.withLock {
            machineOrder.filter { socketIDByEnv[$0] != nil }
        }
    }

    func cachedTerminalSession(id: String) -> TerminalSessionItem? {
        lock.withLock { cachedTerminals[id] }
    }

    func removeCachedTerminalSession(id: String) {
        lock.withLock { _ = cachedTerminals.removeValue(forKey: id) }
    }

    func allCachedTerminalSessions() -> [TerminalSessionItem] {
        lock.withLock { Array(cachedTerminals.values) }
    }

    func rememberPullRequests(_ items: [PrSummaryItem]) {
        lock.withLock {
            for item in items { cachedPullRequests[item.prID] = item }
            if cachedPullRequests.count > Self.maxCachedPullRequests {
                let excess = cachedPullRequests.count - Self.maxCachedPullRequests
                for key in cachedPullRequests.keys.prefix(excess) {
                    cachedPullRequests.removeValue(forKey: key)
                }
            }
        }
    }

    func cachedPullRequest(id: String) -> PrSummaryItem? {
        lock.withLock { cachedPullRequests[id] }
    }

    func cachedReviewComments(forPath path: String) -> [PrReviewCommentItem] {
        lock.withLock { cachedReviewCommentsList.filter { $0.path == path } }
    }

    func firstKnownPullRequestRef() -> [String: Any]? {
        lock.withLock {
            guard let pr = cachedPullRequests.values.first else { return nil }
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
    }

    func pullRequestWireRef(for prID: String) -> [String: Any] {
        if let pr = cachedPullRequest(id: prID) {
            return ["host": "github.com", "repository": pr.repo, "number": pr.number]
        }
        let parts = prID.split(separator: "#", maxSplits: 1)
        let repo = parts.count == 2 ? String(parts[0]) : prID
        let number = parts.count == 2 ? (UInt64(parts[1]) ?? 0) : 0
        return ["host": "github.com", "repository": repo, "number": number]
    }
}
