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

    private static func cardsParamsJSON(includeRemote: Bool, firstPageJSON: String) -> String {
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
        _ = frames.fleetPages.noteFirstPage(firstPage, environmentID: environmentID, socketID: socketID)
        if isZeroIdle { frames.groupsAndJobs.beginAnswer(environmentID: environmentID) }

        let toDispatch: [(topic: String, paramsJSON: String?, cursor: String?)]
        if frames.rpcSession.hasRetainedSubscriptions(for: environmentID),
           let replayed = try? frames.rpcSession.replaySubscriptionsForEnvironment(environmentID: environmentID, socketID: socketID),
           !replayed.isEmpty {
            toDispatch = replayed.filter { $0.topic != "subscribe_fleet" }.map { entry in
                guard entry.topic == "subscribe_cards" else { return (entry.topic, entry.paramsJSON, entry.cursor) }
                let held = entry.cursor ?? (frames.hasLiveCards(environmentID: environmentID) ? frames.cardCursorStore.cursor(for: environmentID) : nil)
                let cursor = isZeroIdle ? nil : held
                let params = Self.cardsParamsJSON(includeRemote: includeRemote, firstPageJSON: firstPage)
                return (entry.topic, params, cursor)
            }
        } else {
            let scopeID = "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)\(environmentID)"
            let coldCursor = isZeroIdle ? nil : resolvedColdStartCardsCursor(for: environmentID)
            toDispatch = Self.initialHostSubscriptionTopics(includeRemote: includeRemote, firstPageJSON: firstPage).map { entry in
                let cursor = entry.topic == "subscribe_cards" ? coldCursor : nil
                _ = try? frames.rpcSession.registerSubscription(scopeID: scopeID, environmentID: environmentID, socketID: socketID, topic: entry.topic, paramsJSON: entry.paramsJSON, cursor: cursor)
                return (entry.topic, entry.paramsJSON, cursor)
            }
        }
        sendCurrentClientPresence(socketID: socketID)
        sendPushCoalesceIfSupported(environmentID: environmentID, socketID: socketID)
        let failed = dispatchSubscriptionBatch(toDispatch, environmentID: environmentID, socketID: socketID)
        if !failed.isEmpty {
            let delays = lock.withLock { subscriptionRetryDelaysNs }
            Task.detached(priority: .utility) { [weak self] in
                guard let self else { return }
                var remaining = failed
                for delayNs in delays {
                    guard !remaining.isEmpty, self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                    if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                    guard self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                    remaining = self.dispatchSubscriptionBatch(remaining, environmentID: environmentID, socketID: socketID)
                }
            }
        }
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

    @discardableResult
    private func promoteConnectedSocket(environmentID: String, socketID: String) -> Bool {
        ensureRustFFIBridgesAttached()
        var wasRevoked = false, replaced: String?
        if connectionRecovery.link.isCancelledDial(socketID: socketID), endCancelledDialThatConnected(environmentID: environmentID, socketID: socketID) {
            return false
        }
        let (resolvedSocket, cancelledWatchdog): (String?, DispatchWorkItem?) = lock.withLock {
            let candidate = socketID.isEmpty ? (socketIDByEnv[environmentID] ?? pendingSocketIDByEnv[environmentID]) : socketID
            guard let candidate, !candidate.isEmpty else { connectionStatusByEnv[environmentID] = .online; return (nil, disarmForegroundReconnectWatchdogLocked()) }
            if pendingSocketIDByEnv[environmentID] == candidate { pendingSocketIDByEnv.removeValue(forKey: environmentID) }
            let previous = socketIDByEnv[environmentID]
            socketIDByEnv[environmentID] = candidate
            connectionStatusByEnv[environmentID] = .online
            invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID); reconnectAttemptByEnv.removeValue(forKey: environmentID)
            wasRevoked = revokedEnvIDs.remove(environmentID) != nil
            let wd = disarmForegroundReconnectWatchdogLocked()
            guard previous != candidate else { return (nil, wd) }
            replaced = previous
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            return (candidate, wd)
        }
        cancelledWatchdog?.cancel()
        // The computer lists this phone again.
        if wasRevoked { LiveRemovedMachines.shared.forget(client: self, environmentID: environmentID) }
        clearPendingDialTimestamp(environmentID: environmentID)
        guard let sock = resolvedSocket else { return false }
        frames.connectionOwners.claim(environmentID: environmentID, socketID: sock)
        if let replaced { retireReplacedSocket(environmentID: environmentID, socketID: replaced) }
        let isRelay = (bridge as? any PenRoamingBridgeProtocol)?.isSocketOnRelay(socketID: sock) ?? false
        reportLink(.connected(isRelay: isRelay, rttMs: nil), environmentID: environmentID, socketID: sock)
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
        return true
    }

    func handlePhoneHelloConnected(environmentID: String, socketID: String) {
        if frames.onFleetPageOneShotCompleted == nil {
            frames.onFleetPageOneShotCompleted = { [weak self] envID, sockID, subID in
                self?.sendFleetPageOneShotUnsubscribe(environmentID: envID, socketID: sockID, subID: subID)
            }
        }
        let promoted = promoteConnectedSocket(environmentID: environmentID, socketID: socketID)
        sendPushCoalesceIfSupported(environmentID: environmentID, socketID: socketID)
        if !promoted { upgradeFirstCardsRequestIfNeeded(environmentID: environmentID, socketID: socketID) }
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
        beginHostSync(environmentID: environmentID, token: subKey)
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
            endHostSync(environmentID: environmentID, token: subKey)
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
        reportLink(.closed(closeCode: closeCode ?? 1006, retryAtMs: nil), environmentID: envID, socketID: socketID)
        if endFailedReplacement(environmentID: envID, socketID: socketID, isRevoked: isRevoked) { return }
        var refusedToo: (socketID: String, generation: UInt64)?
        let (wasActive, wasPending, shouldRetry, allOffline) = lock.withLock { () -> (Bool, Bool, Bool, Bool) in
            let activeMatch = (socketIDByEnv[envID] == socketID || socketID.isEmpty)
            let pendingMatch = (pendingSocketIDByEnv[envID] == socketID)
            if pendingMatch { pendingSocketIDByEnv.removeValue(forKey: envID) }
            if activeMatch {
                socketIDByEnv.removeValue(forKey: envID)
                subscribedThreadsByEnv.removeValue(forKey: envID)
                lastDrainedSocketIDByEnv.removeValue(forKey: envID)
            }
            guard activeMatch || pendingMatch else { return (false, false, false, socketIDByEnv.isEmpty) }
            connectionStatusByEnv[envID] = isRevoked ? .authExpired : pendingSocketIDByEnv[envID] == nil ? .offline : .connecting
            invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
            if isRevoked {
                revokedEnvIDs.insert(envID)
                refusedToo = pendingSocketIDByEnv.removeValue(forKey: envID).map { ($0, socketGenerationByEnv[envID] ?? 0) }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID); reconnectAttemptByEnv.removeValue(forKey: envID)
                return (activeMatch, pendingMatch, false, socketIDByEnv.isEmpty)
            }
            return (activeMatch, pendingMatch, wasGoverned && pairedMachines[envID] != nil, socketIDByEnv.isEmpty)
        }
        guard wasActive || wasPending else { return }
        // The machine would refuse the one that is on its way beside it as well.
        if let refusedToo { giveUpDial(environmentID: envID, socketID: refusedToo.socketID, generation: refusedToo.generation) }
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
        if isRevoked { frames.cardCursorStore.clear(environmentID: environmentID) }
        lock.withLock {
            _ = pushCoalesceSentSocketIDs.remove(socketID)
            if wasActive { _ = cachedUsageLedgerByEnv.removeValue(forKey: environmentID) }
        }
        guard wasActive else { return }
        presenceAndPush.clearSocket(socketID)
        sealedPush.forgetSocket(socketID)
        frames.memory.clear(environmentID, socketID: socketID)
        frames.livePreview.handleDisconnected(environmentID: environmentID, socketID: socketID)
        // Another socket can be up by now, or have said hello. What the machine said on it stays. A machine that removed this phone loses all.
        frames.connectionOwners.release(environmentID: environmentID, socketID: isRevoked ? nil : socketID) {
            frames.fleetPages.disconnect(environmentID: environmentID); frames.groupsWentAway(environmentID: environmentID)
            frames.botSettings.cancelHostStatusWaiters(for: environmentID)
            frames.catalog.clearPoolOwner(for: environmentID)
            cancelRemoteProviderHydrations(forTransport: environmentID)
        }
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: environmentID, on: isRevoked ? nil : socketID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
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

    /// With a socket, only the requests that wait on that one.
    func failPendingRPCs(for environmentID: String, on socketID: String? = nil, error: any Error) {
        let socketID = socketID?.isEmpty == true ? nil : socketID
        let toFail: [CheckedContinuation<String?, any Error>] = lock.withLock {
            var matched: [CheckedContinuation<String?, any Error>] = []
            for (reqID, entry) in pendingRPCs where entry.environmentID == environmentID && (socketID ?? entry.socketID) == entry.socketID {
                matched.append(entry.continuation); pendingRPCs.removeValue(forKey: reqID)
            }
            for key in inFlightReadRPCs.keys.filter({ $0.environmentID == environmentID && (socketID ?? $0.socketID) == $0.socketID }) {
                if let flight = inFlightReadRPCs[key] { matched.append(contentsOf: finishSharedFlightLocked(flight, result: .failure(error))) }
            }
            return matched
        }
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
