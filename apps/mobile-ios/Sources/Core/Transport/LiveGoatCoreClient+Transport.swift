import Foundation

/// Transport socket lifecycle, wake/drain loop, notification coalescing, and target resolution.
extension LiveGoatCoreClient {
    func connectMachineSocket(_ machine: PersistedPairedMachineRecord) throws {
        try connectMachineSocket(machine, demand: .homeOrExisting)
    }

    static let pushCoalesceWindowMs: Int = 300

    static func initialHostSubscriptionTopics(includeRemote: Bool, firstPageJSON: String) -> [(topic: String, paramsJSON: String?)] {
        [
            ("subscribe_cards", cardsParamsJSON(includeRemote: includeRemote, firstPageJSON: firstPageJSON)),
            ("subscribe_projects", nil),
            ("subscribe_providers", nil),
            ("subscribe_inbox", nil),
            ("subscribe_fleet_summary", nil),
            ("subscribe_host_status", nil),
            ("subscribe_settings", nil),
        ]
    }

    static func cardsParamsJSON(includeRemote: Bool, firstPageJSON: String) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "includeRemote": includeRemote, "projectPage": LiveGoatCoreClientProjections.parseJSONObject(firstPageJSON) ?? [:],
        ])
    }

    func sendPushCoalesceIfSupported(environmentID: String, socketID: String) {
        let sock = socketID.isEmpty ? (lock.withLock { socketIDByEnv[environmentID] } ?? "") : socketID
        guard !sock.isEmpty, frames.supportsPushCoalescing(for: environmentID),
              lock.withLock({ pushCoalesceSentSocketIDs.insert(sock).inserted }) else { return }
        do {
            try bridge.sendRawText(socketID: sock, text: LiveGoatCoreClientProjections.encodeJSON(["type": "set_push", "coalesceMs": Self.pushCoalesceWindowMs]))
        } catch {
            lock.withLock { _ = pushCoalesceSentSocketIDs.remove(sock) }
            GoatCoreLog.warning("set_push send failed env=\(environmentID) socketId=\(sock): \(error)")
        }
    }

    func emitInitialHostSubscriptions(environmentID: String, socketID: String) {
        ensureRustFFIBridgesAttached()
        let homeEnvID = socketGovernor.currentHomeEnvironmentID ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let includeRemote = (homeEnvID == nil || homeEnvID == environmentID)
        if frames.fleetPages.forgetHello(notFrom: socketID, environmentID: environmentID) { frames.groupsWentAway(environmentID: environmentID) }
        // Before the hello of the host this holds no optional field, which an older host would refuse.
        let firstPage = frames.fleetPages.firstPageJSON(for: environmentID)
        let isZeroIdle = frames.fleetPages.supportsZeroIdle(for: environmentID)

        var toDispatch: [HostSubscriptionRequest]
        let replayed = frames.rpcSession.hasRetainedSubscriptions(for: environmentID)
            ? (try? frames.rpcSession.replaySubscriptionsForEnvironment(environmentID: environmentID, socketID: socketID)) ?? [] : []
        // A thread opened just before this on the first connection is alone in the list, and everything else is still missing.
        if replayed.contains(where: { $0.topic == "subscribe_cards" }) {
            toDispatch = replayed.filter { $0.topic != "subscribe_fleet" }.map { entry in
                guard entry.topic == "subscribe_cards" else { return (entry.topic, entry.paramsJSON, entry.cursor) }
                let cursor = isZeroIdle ? nil : resolvedReconnectCardsCursor(for: environmentID, replayedCursor: entry.cursor)
                let params = Self.cardsParamsJSON(includeRemote: includeRemote, firstPageJSON: firstPage)
                return (entry.topic, params, cursor)
            }
        } else {
            let scopeID = "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)\(environmentID)"
            let coldCursor = isZeroIdle ? nil : resolvedReconnectCardsCursor(for: environmentID, replayedCursor: nil)
            toDispatch = Self.initialHostSubscriptionTopics(includeRemote: includeRemote, firstPageJSON: firstPage).map { entry in
                let cursor = entry.topic == "subscribe_cards" ? coldCursor : nil
                _ = try? frames.rpcSession.registerSubscription(scopeID: scopeID, environmentID: environmentID, socketID: socketID, topic: entry.topic, paramsJSON: entry.paramsJSON, cursor: cursor)
                return (entry.topic, entry.paramsJSON, cursor)
            }
            toDispatch += replayed.filter { $0.topic == "subscribe_thread" }.map { ($0.topic, $0.paramsJSON, $0.cursor) }
        }
        sendCurrentClientPresence(socketID: socketID)
        sendPushCoalesceIfSupported(environmentID: environmentID, socketID: socketID)
        let cards = toDispatch.first { $0.topic == "subscribe_cards" }
        toDispatch.removeAll { $0.topic == "subscribe_cards" }
        holdFirstCards(environmentID: environmentID, socketID: socketID, cursor: cards?.cursor)
        dispatchWithRetries(toDispatch, environmentID: environmentID, socketID: socketID)
    }

    func dispatchSubscriptionBatch(
        _ entries: [(topic: String, paramsJSON: String?, cursor: String?)],
        environmentID: String,
        socketID: String
    ) -> [(topic: String, paramsJSON: String?, cursor: String?)] {
        var failed: [(topic: String, paramsJSON: String?, cursor: String?)] = []
        for entry in entries {
            var threadKey: String?
            if entry.topic == "subscribe_thread", let obj = entry.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
               let rawThreadID = obj["threadId"] as? String {
                threadKey = Self.threadSubscriptionKey(
                    rawThreadID: rawThreadID, remoteNodeID: (obj["machine"] as? [String: Any])?["nodeId"] as? String
                )
            }
            threadOpens.subscriptionOrder.lock()
            defer { threadOpens.subscriptionOrder.unlock() }
            // The person may have opened this thread on the new socket already.
            if let threadKey, !lock.withLock({ subscribedThreadsByEnv[environmentID, default: []].insert(threadKey).inserted }) { continue }
            if let threadKey { frames.botSettings.runtimeStore.beginReplay(environmentID: environmentID, subscriptionKey: threadKey) }
            let effectiveParams = LiveHostRpcSessionCoordinator.offeringReplayGap(
                topic: entry.topic,
                paramsJSON: Self.sanitizedSubscriptionParamsJSON(topic: entry.topic, paramsJSON: entry.paramsJSON, cursor: entry.cursor),
                cursor: entry.cursor
            )
            do {
                try bridge.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: entry.topic, paramsJSON: effectiveParams, cursor: entry.cursor)
                if let threadKey {
                    noteThreadFeed(environmentID: environmentID, key: threadKey, socketID: socketID, sentParamsJSON: effectiveParams ?? "{}")
                }
            } catch {
                GoatCoreLog.warning("subscribeTopic failed env=\(environmentID) socketId=\(socketID) topic=\(entry.topic): \(error)")
                if let threadKey { lock.withLock { _ = subscribedThreadsByEnv[environmentID]?.remove(threadKey) } }
                failed.append(entry)
            }
        }
        return failed
    }

    func invalidateOfflineShellSummaryLocked() { cachedOfflineShellSummary = nil; offlineShellSummaryGeneration &+= 1 }
    func notifyWorkspaceChanged() { notifyWorkspaceChangedCoalesced(urgent: false) }

    func notifyWorkspaceChangedCoalesced(urgent: Bool = false) {
        let nowNs = DispatchTime.now().uptimeNanoseconds
        let (postNow, cancelled, scheduled): (Bool, DispatchWorkItem?, (DispatchWorkItem, UInt64)?) = lock.withLock {
            if drainBatchActive { drainPendingWorkspaceNotification = true; return (false, nil, nil) }
            let burst = workspaceBurstCoalesceNanoseconds
            if burst == 0 {
                let prev = workspaceBurstWorkItem; workspaceBurstWorkItem = nil; workspaceBurstWorkIsUrgent = false
                workspaceBurstGeneration &+= 1; lastWorkspaceBurstPostedUptimeNs = nowNs; perfWorkspaceNotificationCount &+= 1
                return (true, prev, nil)
            }
            if workspaceBurstWorkItem != nil, !(urgent && !workspaceBurstWorkIsUrgent) { return (false, nil, nil) }
            let window = urgent ? min(workspaceUrgentCoalesceNanoseconds, burst) : burst
            let elapsed = nowNs >= lastWorkspaceBurstPostedUptimeNs ? (nowNs - lastWorkspaceBurstPostedUptimeNs) : window
            let delayNs = urgent ? window : (elapsed >= window ? window : (window - elapsed))
            let prev = workspaceBurstWorkItem
            workspaceBurstGeneration &+= 1; workspaceBurstWorkIsUrgent = urgent
            let token = workspaceBurstGeneration
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                let post = self.lock.withLock { () -> Bool in
                    guard self.workspaceBurstGeneration == token, self.workspaceBurstWorkItem != nil else { return false }
                    self.workspaceBurstWorkItem = nil; self.workspaceBurstWorkIsUrgent = false
                    if self.drainBatchActive { self.drainPendingWorkspaceNotification = true; return false }
                    self.lastWorkspaceBurstPostedUptimeNs = DispatchTime.now().uptimeNanoseconds
                    self.perfWorkspaceNotificationCount &+= 1
                    return true
                }
                if post { NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil) }
            }
            workspaceBurstWorkItem = item
            return (false, prev, (item, delayNs))
        }
        cancelled?.cancel()
        if postNow { NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil) }
        else if let (item, delayNs) = scheduled {
            workspaceNotifyQueue.asyncAfter(deadline: .now() + .nanoseconds(Int(min(delayNs, UInt64(Int.max)))), execute: item)
        }
    }

    func isThreadObservedForCardNotifications(environmentID: String, rawThreadID: String) -> Bool {
        let canonicalTarget = frames.catalog.transportEnvironmentID(forLocalNodeID: environmentID) ?? environmentID
        let matchesFocused = surfaceLock.withLock { () -> Bool in
            guard case .thread(let focusedEnv, let focusedRaw) = focusedThreadSurface else { return false }
            let canonicalFocused = frames.catalog.transportEnvironmentID(forLocalNodeID: focusedEnv) ?? focusedEnv
            if focusedRaw == rawThreadID && (focusedEnv == environmentID || canonicalFocused == canonicalTarget || focusedEnv.isEmpty) { return true }
            if let remote = Self.parseRemoteThreadPrefix(focusedRaw), remote.rawThreadID == rawThreadID {
                let canonicalRemote = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
                return remote.nodeID == environmentID || canonicalRemote == canonicalTarget
            }
            return false
        }
        if matchesFocused { return true }
        let subsByEnv = lock.withLock { subscribedThreadsByEnv }
        if subsByEnv[environmentID]?.contains(rawThreadID) == true || (canonicalTarget != environmentID && subsByEnv[canonicalTarget]?.contains(rawThreadID) == true) {
            return true
        }
        let directKey = "\(environmentID)::\(rawThreadID)", canonicalKey = "\(canonicalTarget)::\(rawThreadID)"
        return subsByEnv.values.contains { subs in
            subs.contains(directKey) || subs.contains(canonicalKey) || subs.contains { entry in
                guard let range = entry.range(of: "::"), String(entry[range.upperBound...]) == rawThreadID else { return false }
                let node = String(entry[..<range.lowerBound])
                return (frames.catalog.transportEnvironmentID(forLocalNodeID: node) ?? node) == canonicalTarget
            }
        }
    }

    func notifyTerminalsChanged() {
        let post = lock.withLock { () -> Bool in
            if drainBatchActive { drainPendingTerminalsNotification = true; return false }
            return true
        }
        if post { NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil) }
    }

    func invalidateOutboxEmptyCache(for environmentID: String?) {
        lock.withLock {
            if let envID = environmentID, !envID.isEmpty {
                outboxEmptyConfirmedEnvs.remove(envID)
                outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
            } else {
                outboxEmptyConfirmedEnvs.removeAll()
                for envID in Set(machineOrder).union(outboxGenerationByEnv.keys) {
                    outboxGenerationByEnv[envID] = (outboxGenerationByEnv[envID] ?? 0) &+ 1
                }
            }
        }
    }

    func notifyThreadChanged(
        environmentID: String, rawThreadID: String,
        deltaItemID: String? = nil, deltaOffsetUTF16: UInt64? = nil,
        deltaText: String? = nil, deltaIsFinal: Bool? = nil, deltaRevision: UInt64? = nil
    ) {
        var userInfo: [AnyHashable: Any] = [
            "threadId": HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID),
            "rawThreadId": rawThreadID, "environmentId": environmentID,
        ]
        if let deltaItemID { userInfo["deltaItemId"] = deltaItemID }
        if let deltaOffsetUTF16 { userInfo["deltaOffsetUtf16"] = deltaOffsetUTF16 }
        if let deltaText { userInfo["deltaText"] = deltaText }
        if let deltaIsFinal { userInfo["deltaIsFinal"] = deltaIsFinal }
        if let deltaRevision { userInfo["deltaRevision"] = deltaRevision }
        // A machine can be paired under an ID that is not its node ID. Frames through a hub name the node.
        if let paired = frames.catalog.transportEnvironmentID(forLocalNodeID: environmentID), paired != environmentID {
            userInfo["pairedEnvironmentId"] = paired
        }
        NotificationCenter.default.post(name: .goatLiveThreadDidChange, object: nil, userInfo: userInfo)
    }

    private static let maxSupersededSocketIDsPerEnv = 64

    func recordSupersededSocketLocked(environmentID: String, socketID: String) {
        guard !socketID.isEmpty else { return }
        var history = supersededSocketIDsByEnv[environmentID] ?? []
        history.removeAll { $0 == socketID }
        history.append(socketID)
        if history.count > Self.maxSupersededSocketIDsPerEnv {
            history.removeFirst(history.count - Self.maxSupersededSocketIDsPerEnv)
        }
        supersededSocketIDsByEnv[environmentID] = history
    }

    @discardableResult
    private func promoteConnectedSocket(environmentID: String, socketID: String) -> String? {
        ensureRustFFIBridgesAttached()
        guard !machineStore.currentOverrides().isDisabled(environmentID) else { return nil }
        var wasRevoked = false
        let (activeSocket, resolvedSocket, supersededSocket, staleRPCs, cancelledWatchdog): (String?, String?, String?, [CheckedContinuation<String?, any Error>], DispatchWorkItem?) = lock.withLock {
            let candidate = socketID.isEmpty ? (socketIDByEnv[environmentID] ?? pendingSocketIDByEnv[environmentID]) : socketID
            guard let candidate, !candidate.isEmpty else { return (nil, nil, nil, [], nil) }
            let previous = socketIDByEnv[environmentID]
            let currentPending = pendingSocketIDByEnv[environmentID]
            // A managed ID includes its generation. Only a previously live socket can return during transient backoff when no live socket exists.
            if candidate.hasPrefix("pen-\(environmentID)-") {
                let returning = previous == nil && candidate == interruptedSocketIDByEnv[environmentID] && reconnectTokenByEnv[environmentID] != nil
                guard candidate == currentPending || candidate == previous || returning else { return (nil, nil, nil, [], nil) }
            } else if candidate != currentPending {
                if supersededSocketIDsByEnv[environmentID]?.contains(candidate) == true {
                    // Reject late connected/hello from a previously superseded or explicitly closed unmanaged socket
                    // unconditionally, even after its replacement disconnects (`previous == nil`).
                    return (nil, nil, nil, [], nil)
                }
                if candidate == interruptedSocketIDByEnv[environmentID],
                   reconnectTokenByEnv[environmentID] == nil || previous != nil {
                    interruptedSocketIDByEnv.removeValue(forKey: environmentID)
                    recordSupersededSocketLocked(environmentID: environmentID, socketID: candidate)
                    return (nil, nil, nil, [], nil)
                }
            }
            if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: environmentID), interrupted != candidate {
                recordSupersededSocketLocked(environmentID: environmentID, socketID: interrupted)
            }
            if currentPending == candidate { pendingSocketIDByEnv.removeValue(forKey: environmentID) }
            if let previous, previous != candidate {
                recordSupersededSocketLocked(environmentID: environmentID, socketID: previous)
            }
            socketIDByEnv[environmentID] = candidate
            connectionStatusByEnv[environmentID] = .online
            invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID); reconnectAttemptByEnv.removeValue(forKey: environmentID)
            wasRevoked = revokedEnvIDs.remove(environmentID) != nil
            let wd = disarmForegroundReconnectWatchdogLocked()
            guard previous != candidate else { return (candidate, nil, nil, [], wd) }
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            lastDrainedSocketIDByEnv.removeValue(forKey: environmentID)
            // Drain RPCs bound strictly to the superseded socket under lock so new-socket RPCs can never be failed.
            let stale = previous.map {
                drainPendingRPCsLocked(
                    for: environmentID,
                    socketID: $0,
                    error: GoatCoreError.rpcFailure(message: "The connection was replaced.")
                )
            } ?? []
            return (candidate, candidate, previous, stale, wd)
        }
        cancelledWatchdog?.cancel()
        staleRPCs.forEach { $0.resume(throwing: GoatCoreError.rpcFailure(message: "The connection was replaced.")) }
        if let supersededSocket, let sock = resolvedSocket {
            let replaceReason = consumeParallelReplacementReason(environmentID: environmentID, promotedSocketID: sock) ?? "parallel-replaced"
            lock.withLock { _ = pushCoalesceSentSocketIDs.remove(supersededSocket) }
            presenceAndPush.clearSocket(supersededSocket)
            sealedPush.forgetSocket(supersededSocket)
            heldFirstCards.forget(environmentID: environmentID, socketID: supersededSocket)
            bridge.closeManagedSocket(socketID: supersededSocket, reason: replaceReason)
        } else if let sock = resolvedSocket {
            clearParallelReplacementIntent(environmentID: environmentID, pendingSocketID: sock)
        }
        // The computer lists this phone again.
        if wasRevoked { LiveRemovedMachines.shared.forget(client: self, environmentID: environmentID) }
        clearPendingDialTimestamp(environmentID: environmentID)
        guard let sock = resolvedSocket else { return activeSocket }
        socketGovernor.confirmConnected(environmentID: environmentID, socketID: sock)
        let failover = socketGovernor.reportHubHealth(environmentID: environmentID, health: .healthy)
        applyGovernorEvictions(failover.evicted)
        _ = promoteFailoverActiveHubIfNeeded(failover.state, dialIfDisconnected: false)
        scheduleFailoverDeadlineTimerIfNeeded()
        _ = try? frames.rpcSession.attachSocket(environmentID: environmentID, socketID: sock)
        resendThreadMachineInterest(environmentID: environmentID)
        emitInitialHostSubscriptions(environmentID: environmentID, socketID: sock)
        resubscribeFocusedThreadIfNeeded(environmentID: environmentID)
        LiveSubscriptionHub.shared.moveSubscriptions(of: self, environmentID: environmentID, to: sock)
        if hasRemotePoolHubBotsToFetch() { scheduleRemotePoolHubBotHydrationInBackground() }
        scheduleOutboxDrainOnReconnect(environmentID: environmentID, socketID: sock)
        return activeSocket
    }

    func handlePhoneHelloConnected(environmentID: String, socketID: String) {
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] envID, sockID, subID in
                self?.sendFleetPageOneShotUnsubscribe(environmentID: envID, socketID: sockID, subID: subID)
            }
        }
        guard let activeSocket = promoteConnectedSocket(environmentID: environmentID, socketID: socketID),
              lock.withLock({ socketIDByEnv[environmentID] == activeSocket }) else { return }
        sendPushCoalesceIfSupported(environmentID: environmentID, socketID: activeSocket)
        requestCardsAfterHello(environmentID: environmentID, socketID: activeSocket)
    }

    func resubscribeFocusedThreadIfNeeded(environmentID: String) {
        guard let target = focusedThreadTarget(), target.transportEnvironmentID == environmentID else { return }
        // The thread may be reached another way than when it was opened, directly instead of through the hub.
        publishFocusedThreadSurface()
        ensureThreadSubscribed(environmentID: environmentID, rawThreadID: target.wireThreadID, remoteMachineWire: target.remoteMachineWire)
        notifyThreadChanged(environmentID: target.ownerNodeID, rawThreadID: target.wireThreadID)
    }

    /// While a thread waits for its first page only the load itself subscribes (`afterFirstPage`), once the page settled. Any
    /// other caller's request waits for the end of the load. `cursor` limits the replay to the lines after it.
    func ensureThreadSubscribed(
        environmentID: String, rawThreadID: String, remoteMachineWire: [String: Any]? = nil, afterFirstPage: Bool = false,
        cursor: ThreadFeedCursor? = nil
    ) {
        let subKey = Self.threadSubscriptionKey(rawThreadID: rawThreadID, remoteNodeID: remoteMachineWire?["nodeId"] as? String)
        if !afterFirstPage, threadOpens.defersSubscription(environmentID: environmentID, key: subKey) { return }
        let scopeID = "\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(environmentID)::\(subKey)"
        // One at a time: ending an evicted thread must not overtake the same thread being subscribed again.
        threadOpens.subscriptionOrder.lock()
        defer { threadOpens.subscriptionOrder.unlock() }
        // Read under the lock: a feed that just ended is forgotten first, and its retry is noted right after.
        if connectionRecovery.holdsThread(environmentID: environmentID, key: subKey) { return }
        guard let socketID: String = lock.withLock({
            guard let sock = socketIDByEnv[environmentID], subscribedThreadsByEnv[environmentID, default: []].insert(subKey).inserted else { return nil }
            return sock
        }) else { return frames.rpcSession.touchSubscription(environmentID: environmentID, scopeID: scopeID) }
        // A phone asks for the last turns in batches; `read_page` brings the messages (RN threadMethod.ts:1772-1785).
        var payload: [String: Any] = ["threadId": rawThreadID, "compactWindow": true, "acceptBatches": true]
        if let remoteMachineWire { payload["machine"] = remoteMachineWire }
        let params = LiveGoatCoreClientProjections.encodeJSON(payload)
        let sent = LiveHostRpcSessionCoordinator.offeringReplayGap(topic: "subscribe_thread", paramsJSON: params, cursor: cursor?.json) ?? params
        threadOpens.beginReplay(environmentID: environmentID, key: subKey)
        frames.botSettings.runtimeStore.beginReplay(environmentID: environmentID, subscriptionKey: subKey)
        do {
            try bridge.subscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: "subscribe_thread", paramsJSON: sent, cursor: cursor?.json
            )
            noteThreadFeed(environmentID: environmentID, key: subKey, socketID: socketID, sentParamsJSON: sent)
            // Kept without the cursor: the next connection asks for the last turns, not for everything since this moment.
            _ = try? frames.rpcSession.registerSubscription(
                scopeID: scopeID, environmentID: environmentID, socketID: socketID, topic: "subscribe_thread", paramsJSON: params, cursor: nil,
                keepingScopes: focusedThreadSubscriptionScopes(environmentID: environmentID),
                onEvicted: { [weak self] in self?.endEvictedThreadSubscriptions($0, socketID: socketID) }
            )
        } catch {
            GoatCoreLog.warning("subscribe_thread failed env=\(environmentID) thread=\(subKey): \(error)")
            threadOpens.endReplay(environmentID: environmentID, key: subKey)
            lock.withLock { if socketIDByEnv[environmentID] == socketID { _ = subscribedThreadsByEnv[environmentID]?.remove(subKey) } }
        }
    }

    func scheduleDrain() {
        let start = lock.withLock { () -> Bool in drainPending = true; guard !isDraining else { return false }; isDraining = true; return true }
        if start { drainQueue.async { [weak self] in self?.runDrainLoop() } }
    }

    func waitForDrainIdle() async {
        await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
            reconnectQueue.async { self.drainQueue.async { c.resume() } }
        }
    }

    private func runDrainLoop() {
        while autoreleasepool(invoking: {
            lock.withLock { drainPending = false; drainBatchActive = true; drainPendingWorkspaceNotification = false; drainPendingTerminalsNotification = false }
            var remainingMore = false
            for _ in 0..<Self.maxDrainBatchesPerPass {
                let batch = bridge.drainChanges(maxItems: 64)
                batch.changes.forEach(handleChange)
                remainingMore = batch.hasMore
                if !remainingMore { break }
            }
            let (postWS, postTerm, more) = lock.withLock { () -> (Bool, Bool, Bool) in
                drainBatchActive = false
                let ws = drainPendingWorkspaceNotification, term = drainPendingTerminalsNotification
                drainPendingWorkspaceNotification = false; drainPendingTerminalsNotification = false
                if remainingMore { drainPending = true }
                if drainPending { return (ws, term, true) }
                isDraining = false; return (ws, term, false)
            }
            if postWS { notifyWorkspaceChangedCoalesced(urgent: false) }
            if postTerm { NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil) }
            return more
        }) {}
    }

    private func handleChange(_ change: NativeClientChange) {
        switch change {
        case .rpcResponseReceived(_, let reqID, let ok, let resultJSON, let errorCode, let errorMessage):
            deliverRPCResponse(requestID: reqID, result: ok ? .success(resultJSON) : .failure(LiveHostRpcSessionCoordinator.mapRpcError(errorCode: errorCode, errorReason: nil, message: errorMessage)))
        case .socketStateChanged(let envID, let socketID, let state, let detail):
            let lower = state.lowercased()
            if lower == "connected" || lower == "open" {
                promoteConnectedSocket(environmentID: envID, socketID: socketID)
                notifyWorkspaceChangedCoalesced(urgent: true)
            } else {
                handleSocketDisconnected(environmentID: envID, socketID: socketID, detail: detail)
            }
        case .threadDeltaAvailable(let envID, let threadID, let rev, let itemID, let off, let text, let isFinal):
            notifyThreadChanged(environmentID: envID, rawThreadID: threadID, deltaItemID: itemID, deltaOffsetUTF16: off, deltaText: text, deltaIsFinal: isFinal, deltaRevision: rev)
        case .outboxChanged(let envID, let reqID):
            invalidateOutboxEmptyCache(for: envID.isEmpty ? nil : envID)
            if !reqID.isEmpty { try? bridge.ackOutboxDelivered(clientRequestID: reqID) }
        case .workspaceSnapshotChanged, .inboxSummaryUpdated:
            lock.withLock { workspaceStateGeneration &+= 1 }
            notifyWorkspaceChanged()
        case .hostFrameText, .unknown:
            break
        }
    }

    private func handleSocketDisconnected(environmentID envID: String, socketID: String, detail: String?) {
        ensureRustFFIBridgesAttached()
        clearPendingDialTimestamp(environmentID: envID)
        let wasGoverned = socketGovernor.shouldAutoReconnect(environmentID: envID)
        socketGovernor.releaseSocket(environmentID: envID, socketID: socketID)
        let closeCode = effectiveSocketCloseCode(environmentID: envID, socketID: socketID, detail: detail)
        let isRevoked = closeCode == 4401
        if closeCode == Self.relayDataCapCode, isCurrentSocket(environmentID: envID, socketID: socketID) {
            connectionRecovery.noteDataCap(environmentID: envID)
        }
        let (wasActive, wasPending, keptLiveSocket, shouldRetry, allOffline) = lock.withLock { () -> (Bool, Bool, Bool, Bool, Bool) in
            let activeMatch = (socketIDByEnv[envID] == socketID || socketID.isEmpty)
            let pendingMatch = (pendingSocketIDByEnv[envID] == socketID)
            if pendingMatch {
                pendingSocketIDByEnv.removeValue(forKey: envID)
                if !activeMatch { recordSupersededSocketLocked(environmentID: envID, socketID: socketID) }
            }
            if activeMatch {
                if let prevInterrupted = interruptedSocketIDByEnv.removeValue(forKey: envID), prevInterrupted != socketID {
                    recordSupersededSocketLocked(environmentID: envID, socketID: prevInterrupted)
                }
                interruptedSocketIDByEnv[envID] = closeCode == 1006 && wasGoverned ? socketID : nil
                let closedActive = socketIDByEnv.removeValue(forKey: envID)
                if let closedActive, interruptedSocketIDByEnv[envID] != closedActive {
                    recordSupersededSocketLocked(environmentID: envID, socketID: closedActive)
                }
                subscribedThreadsByEnv.removeValue(forKey: envID)
                lastDrainedSocketIDByEnv.removeValue(forKey: envID)
            }
            guard activeMatch || pendingMatch else { return (false, false, false, false, socketIDByEnv.isEmpty) }
            if pendingMatch && !activeMatch && !isRevoked && socketIDByEnv[envID] != nil {
                // Parallel replacement dial failed while the primary socket is still open and healthy.
                return (false, true, true, false, false)
            }
            connectionStatusByEnv[envID] = isRevoked ? .authExpired : .offline
            invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
            if isRevoked {
                revokedEnvIDs.insert(envID)
                if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: envID) {
                    recordSupersededSocketLocked(environmentID: envID, socketID: interrupted)
                }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID); reconnectAttemptByEnv.removeValue(forKey: envID)
                return (activeMatch, pendingMatch, false, false, socketIDByEnv.isEmpty)
            }
            return (activeMatch, pendingMatch, false, wasGoverned && pairedMachines[envID] != nil, socketIDByEnv.isEmpty)
        }
        guard wasActive || wasPending else { return }
        if keptLiveSocket {
            clearParallelReplacementIntent(environmentID: envID, pendingSocketID: socketID)
            return
        }
        if isRevoked {
            (bridge as? any NativeSupervisorBridgeProtocol)?.syncSupervisorRevokeHost(envID)
            syncHubFailoverCatalog()
        } else {
            let failover = socketGovernor.reportHubHealth(environmentID: envID, health: .down)
            applyGovernorEvictions(failover.evicted)
            _ = promoteFailoverActiveHubIfNeeded(failover.state, dialIfDisconnected: true, excludingDisconnectedEnvID: envID)
            scheduleFailoverDeadlineTimerIfNeeded()
        }
        performSocketClosedTeardown(environmentID: envID, socketID: socketID, wasActive: wasActive, closeCode: closeCode, isRevoked: isRevoked)
        if isRevoked { purgeDataAfterRevocation(environmentID: envID) }
        notifyWorkspaceChangedCoalesced(urgent: true)
        if shouldRetry { scheduleReconnectBackoff(for: envID) }
        if allOffline { armForegroundReconnectWatchdogIfNeeded() }
    }

    func performSocketClosedTeardown(environmentID: String, socketID: String, wasActive: Bool, closeCode: UInt16?, isRevoked: Bool) {
        frames.rpcSession.onSocketClosed(environmentID: environmentID, socketID: socketID, closeCode: closeCode)
        connectionRecovery.endActionProbes(ofClosedSocket: socketID)
        heldFirstCards.forget(environmentID: environmentID, socketID: socketID)
        if isRevoked { frames.cardCursorStore.clear(environmentID: environmentID) }
        lock.withLock {
            _ = pushCoalesceSentSocketIDs.remove(socketID)
            if wasActive { _ = cachedUsageLedgerByEnv.removeValue(forKey: environmentID) }
        }
        guard wasActive else { return }
        presenceAndPush.clearSocket(socketID)
        sealedPush.forgetSocket(socketID)
        frames.waitingReads.hostGone(environmentID)
        frames.fleetPages.disconnect(environmentID: environmentID); frames.groupsWentAway(environmentID: environmentID)
        frames.memory.clear(environmentID, socketID: socketID)
        frames.threadWork.disconnected(transportID: environmentID)
        frames.livePreview.handleDisconnected(environmentID: environmentID)
        frames.botSettings.cancelHostStatusWaiters(for: environmentID)
        frames.catalog.clearPoolOwner(for: environmentID)
        cancelRemoteProviderHydrations(forTransport: environmentID)
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: environmentID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
    }

    func deliverRPCResponse(requestID: String, result: Result<String?, any Error>) {
        frames.rpcSession.completeExternalRequestID(requestID)
        let conts: [CheckedContinuation<String?, any Error>] = lock.withLock {
            if let entry = pendingRPCs.removeValue(forKey: requestID) { return [entry.continuation] }
            if let flight = sharedFlightByRequestID[requestID] { return finishSharedFlightLocked(flight, result: result) }
            if earlyRPCResponses[requestID] == nil {
                earlyRPCOrder.append(requestID)
                if earlyRPCOrder.count > Self.maxEarlyResponses { earlyRPCResponses.removeValue(forKey: earlyRPCOrder.removeFirst()) }
            }
            earlyRPCResponses[requestID] = result
            return []
        }
        conts.forEach { $0.resume(with: result) }
    }

    func resolvePendingRPCOnly(requestID: String, result: Result<String?, any Error>) {
        lock.withLock { pendingRPCs.removeValue(forKey: requestID)?.continuation }?.resume(with: result)
    }

    func drainPendingRPCsLocked(for environmentID: String, socketID: String? = nil, error: any Error) -> [CheckedContinuation<String?, any Error>] {
        var matched: [CheckedContinuation<String?, any Error>] = []
        for (reqID, entry) in pendingRPCs where entry.environmentID == environmentID && (socketID == nil || entry.socketID == socketID) {
            matched.append(entry.continuation); pendingRPCs.removeValue(forKey: reqID)
        }
        for key in inFlightReadRPCs.keys.filter({ $0.environmentID == environmentID && (socketID == nil || $0.socketID == socketID) }) {
            if let flight = inFlightReadRPCs[key] { matched.append(contentsOf: finishSharedFlightLocked(flight, result: .failure(error))) }
        }
        return matched
    }

    func failPendingRPCs(for environmentID: String, socketID: String? = nil, error: any Error) {
        let toFail = lock.withLock { drainPendingRPCsLocked(for: environmentID, socketID: socketID, error: error) }
        toFail.forEach { $0.resume(throwing: error) }
    }

    func resolveEnvironmentID(explicit: String?) throws -> String {
        if let trimmed = explicit?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty { return trimmed }
        if let pairedActive = lock.withLock({ (activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil }) ?? machineOrder.first }) { return pairedActive }
        throw GoatCoreError.environmentOffline(environmentID: "none")
    }

    func resolveEnvironmentAndThread(scopedOrRawThreadID: String?) throws -> (environmentID: String, threadID: String) {
        if let value = scopedOrRawThreadID, let parsed = HostScopedThreadID.parse(value) { return (parsed.environmentID, parsed.threadID) }
        return (try resolveEnvironmentID(explicit: nil), scopedOrRawThreadID.map(HostScopedThreadID.rawThreadID(from:)) ?? "")
    }

    func resolveDecisionTarget(decisionID: String) throws -> (environmentID: String, threadID: String) {
        if let meta = frames.inboxResolutionMeta(for: decisionID), !meta.threadID.isEmpty { return (meta.environmentID, meta.threadID) }
        if let target = frames.threadRequestTarget(for: decisionID) { return target }
        if let parsed = HostScopedThreadID.parse(decisionID) { return (parsed.environmentID, parsed.threadID) }
        if let match = (try? bridge.listActivityItems(environmentID: nil))?.first(where: { $0.id == decisionID || $0.threadID == decisionID }) {
            return (match.environmentID, match.threadID)
        }
        throw GoatCoreError.rpcFailure(message: "Unable to resolve host thread for inbox item '\(decisionID)'.")
    }
}
