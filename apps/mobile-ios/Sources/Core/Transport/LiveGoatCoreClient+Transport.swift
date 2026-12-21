import Foundation

/// Transport socket lifecycle, wake/drain loop, notification coalescing, and target resolution
/// for `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    func connectMachineSocket(_ machine: PersistedPairedMachineRecord) throws {
        try connectMachineSocket(machine, demand: .homeOrExisting)
    }

    /// Default host push/1 coalescing window in milliseconds (matches RN `PHONE_PUSH_COALESCE_MS = 300`).
    static let pushCoalesceWindowMs: Int = 300

    /// Builds initial host subscription topics:
    /// - Home Hub (Socket #1): `includeRemote: true` to relay all 20–100 fleet machines over 1 socket.
    /// - Direct Peer (Socket #2): `includeRemote: false` to prevent O(M²) duplicate remote card floods.
    /// - Drops redundant `subscribe_fleet` (`+Catalog.swift` already uses `fleet_summary` exclusively).
    static func initialHostSubscriptionTopics(
        includeRemote: Bool,
        launchPages: Bool = true,
        crossMachineLaunchPages: Bool = false
    ) -> [(topic: String, paramsJSON: String?)] {
        let projectPage = makeInitialProjectPagePayload(
            launchPages: launchPages,
            crossMachineLaunchPages: crossMachineLaunchPages
        )
        return [
            ("subscribe_cards", LiveGoatCoreClientProjections.encodeJSON(["includeRemote": includeRemote, "projectPage": projectPage])),
            ("subscribe_projects", nil),
            ("subscribe_providers", nil),
            ("subscribe_inbox", nil),
            ("subscribe_fleet_summary", nil),
            ("subscribe_host_status", nil),
            ("subscribe_settings", nil),
        ]
    }

    private static func makeInitialProjectPagePayload(
        launchPages: Bool,
        crossMachineLaunchPages: Bool
    ) -> [String: Any] {
        var projectPage: [String: Any] = ["kind": "initial", "sort": "settled"]
        if launchPages {
            projectPage["launchChildren"] = true
            if crossMachineLaunchPages { projectPage["crossMachineLaunchChildren"] = true }
        }
        return projectPage
    }

    /// Sends `{"type":"set_push","coalesceMs":300}` once per live socket when the host advertises
    /// `push/1` (via `phone_hello.capabilities` or `host_status.push == true`).
    func sendPushCoalesceIfSupported(environmentID: String, socketID: String) {
        let resolvedSocketID: String = socketID.isEmpty
            ? (lock.withLock { socketIDByEnv[environmentID] } ?? "")
            : socketID
        guard !resolvedSocketID.isEmpty, frames.supportsPushCoalescing(for: environmentID) else {
            return
        }
        let shouldSend = lock.withLock { pushCoalesceSentSocketIDs.insert(resolvedSocketID).inserted }
        guard shouldSend else { return }
        let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "set_push",
            "coalesceMs": Self.pushCoalesceWindowMs,
        ])
        do {
            try bridge.sendRawText(socketID: resolvedSocketID, text: frameJSON)
        } catch {
            lock.withLock { _ = pushCoalesceSentSocketIDs.remove(resolvedSocketID) }
            GoatCoreLog.warning("set_push send failed env=\(environmentID) socketId=\(resolvedSocketID): \(error)")
        }
    }

    /// Registers initial host topics (first connect) or replays all retained host + thread
    /// subscriptions via Rust `HostRpcClientHandle.replaySubscriptionsForEnvironment` (reconnect).
    func emitInitialHostSubscriptions(environmentID: String, socketID: String) {
        let homeEnvID = socketGovernor.currentHomeEnvironmentID
            ?? lock.withLock { activeMachineID ?? machineOrder.first }
        let includeRemote = (homeEnvID == nil || homeEnvID == environmentID)
        let launchPages = frames.fleetPages.hasNegotiatedHello(for: environmentID)
            ? frames.fleetPages.supportsLaunchPages(for: environmentID)
            : true
        let crossMachineLaunch = launchPages && frames.fleetPages.supportsCrossMachineLaunchPages(for: environmentID)
        if crossMachineLaunch {
            _ = frames.fleetPages.markCrossMachineLaunchSubscribed(environmentID: environmentID, socketID: socketID)
        }
        let toDispatch: [(topic: String, paramsJSON: String?, cursor: String?)]
        if frames.rpcSession.hasRetainedSubscriptions(for: environmentID),
           let replayed = try? frames.rpcSession.replaySubscriptionsForEnvironment(
               environmentID: environmentID,
               socketID: socketID
           ),
           !replayed.isEmpty {
            toDispatch = replayed.filter { $0.topic != "subscribe_fleet" }.map { entry in
                if entry.topic == "subscribe_cards" {
                    let resolvedCursor = entry.cursor
                        ?? (frames.hasLiveCards(environmentID: environmentID)
                            ? frames.cardCursorStore.cursor(for: environmentID)
                            : nil)
                    let projectPage = Self.makeInitialProjectPagePayload(
                        launchPages: launchPages,
                        crossMachineLaunchPages: crossMachineLaunch
                    )
                    let params = LiveGoatCoreClientProjections.encodeJSON(["includeRemote": includeRemote, "projectPage": projectPage])
                    return (entry.topic, params, resolvedCursor)
                }
                return (entry.topic, entry.paramsJSON, entry.cursor)
            }
        } else {
            let scopeID = "\(LiveHostRpcSessionCoordinator.initialHostScopePrefix)\(environmentID)"
            let coldStartCardsCursor = resolvedColdStartCardsCursor(for: environmentID)
            toDispatch = Self.initialHostSubscriptionTopics(
                includeRemote: includeRemote,
                launchPages: launchPages,
                crossMachineLaunchPages: crossMachineLaunch
            ).map { entry in
                let initialCursor = (entry.topic == "subscribe_cards") ? coldStartCardsCursor : nil
                _ = try? frames.rpcSession.registerSubscription(
                    scopeID: scopeID,
                    environmentID: environmentID,
                    socketID: socketID,
                    topic: entry.topic,
                    paramsJSON: entry.paramsJSON,
                    cursor: initialCursor
                )
                return (entry.topic, entry.paramsJSON, initialCursor)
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
                    guard !remaining.isEmpty, self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else {
                        return
                    }
                    if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                    guard self.isCurrentSocket(environmentID: environmentID, socketID: socketID) else { return }
                    remaining = self.dispatchSubscriptionBatch(remaining, environmentID: environmentID, socketID: socketID)
                }
            }
        }
    }

    private func dispatchSubscriptionBatch(
        _ entries: [(topic: String, paramsJSON: String?, cursor: String?)],
        environmentID: String,
        socketID: String
    ) -> [(topic: String, paramsJSON: String?, cursor: String?)] {
        var failed: [(topic: String, paramsJSON: String?, cursor: String?)] = []
        for entry in entries {
            let effectiveParamsJSON = Self.sanitizedSubscriptionParamsJSON(
                topic: entry.topic,
                paramsJSON: entry.paramsJSON,
                cursor: entry.cursor
            )
            do {
                try bridge.subscribeTopic(
                    socketID: socketID,
                    environmentID: environmentID,
                    topic: entry.topic,
                    paramsJSON: effectiveParamsJSON,
                    cursor: entry.cursor
                )
                if entry.topic == "subscribe_thread",
                   let params = entry.paramsJSON,
                   let obj = LiveGoatCoreClientProjections.parseJSONObject(params),
                   let rawThreadID = obj["threadId"] as? String {
                    let remoteNode = (obj["machine"] as? [String: Any])?["nodeId"] as? String
                    let key = (remoteNode?.isEmpty == false) ? "\(remoteNode!)::\(rawThreadID)" : rawThreadID
                    lock.withLock { _ = subscribedThreadsByEnv[environmentID, default: []].insert(key) }
                } else if entry.topic == "subscribe_providers",
                          let params = entry.paramsJSON,
                          let obj = LiveGoatCoreClientProjections.parseJSONObject(params),
                          let remoteNode = (obj["machine"] as? [String: Any])?["nodeId"] as? String,
                          !remoteNode.isEmpty {
                    lock.withLock { _ = subscribedRemoteProvidersByEnv[environmentID, default: []].insert(remoteNode) }
                }
            } catch {
                GoatCoreLog.warning("subscribeTopic failed env=\(environmentID) socketId=\(socketID) topic=\(entry.topic): \(error)")
                failed.append(entry)
            }
        }
        return failed
    }

    func invalidateOfflineShellSummaryLocked() {
        cachedOfflineShellSummary = nil
        offlineShellSummaryGeneration &+= 1
    }

    func notifyWorkspaceChanged() {
        notifyWorkspaceChangedCoalesced(urgent: false)
    }

    /// Coalesces and throttles workspace change notifications:
    /// - Steady bursts (`card_changed`, `fleet_delta`, drain wake): at most 1 notification per
    ///   `workspaceBurstCoalesceNanoseconds` (default 250ms, matching RN `CARD_UPDATE_BATCH_MS`)
    ///   so 9,622-card catch-up & 21-host chatter never peg CPU at 80–127% with continuous O(N) rebuilds.
    /// - Urgent milestones (`bot_changed`, `cards_caught_up`, `inbox`, connect/disconnect): coalesced
    ///   within `workspaceUrgentCoalesceNanoseconds` (40ms) so Bots 5/5 & catch-up render promptly
    ///   without synchronous NotificationCenter storms.
    func notifyWorkspaceChangedCoalesced(urgent: Bool = false) {
        let nowNs = DispatchTime.now().uptimeNanoseconds
        let (postImmediateNow, cancelledBurst, workToSchedule): (Bool, DispatchWorkItem?, (item: DispatchWorkItem, delayNs: UInt64)?) = lock.withLock {
            if drainBatchActive {
                drainPendingWorkspaceNotification = true
                return (false, nil, nil)
            }
            let burstWindow = workspaceBurstCoalesceNanoseconds
            if burstWindow == 0 {
                let pendingBurst = workspaceBurstWorkItem
                workspaceBurstWorkItem = nil
                workspaceBurstWorkIsUrgent = false
                workspaceBurstGeneration &+= 1
                lastWorkspaceBurstPostedUptimeNs = nowNs
                perfWorkspaceNotificationCount &+= 1
                return (true, pendingBurst, nil)
            }
            let effectiveWindow = urgent ? min(workspaceUrgentCoalesceNanoseconds, burstWindow) : burstWindow
            if workspaceBurstWorkItem != nil {
                // Upgrade an already-scheduled slow burst timer to the shorter urgent window when
                // `bot_changed` / `cards_caught_up` arrives; otherwise keep the existing timer.
                guard urgent && !workspaceBurstWorkIsUrgent else {
                    return (false, nil, nil)
                }
            }
            let previousPending = workspaceBurstWorkItem
            let delayNs: UInt64
            if urgent {
                delayNs = effectiveWindow
            } else {
                let elapsed = nowNs >= lastWorkspaceBurstPostedUptimeNs ? (nowNs - lastWorkspaceBurstPostedUptimeNs) : effectiveWindow
                delayNs = elapsed >= effectiveWindow ? effectiveWindow : (effectiveWindow - elapsed)
            }
            workspaceBurstGeneration &+= 1
            workspaceBurstWorkIsUrgent = urgent
            let token = workspaceBurstGeneration
            let item = DispatchWorkItem { [weak self] in
                guard let self else { return }
                let shouldPost = self.lock.withLock { () -> Bool in
                    guard self.workspaceBurstGeneration == token, self.workspaceBurstWorkItem != nil else {
                        return false
                    }
                    self.workspaceBurstWorkItem = nil
                    self.workspaceBurstWorkIsUrgent = false
                    if self.drainBatchActive {
                        self.drainPendingWorkspaceNotification = true
                        return false
                    }
                    self.lastWorkspaceBurstPostedUptimeNs = DispatchTime.now().uptimeNanoseconds
                    self.perfWorkspaceNotificationCount &+= 1
                    return true
                }
                if shouldPost {
                    NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
                }
            }
            workspaceBurstWorkItem = item
            return (false, previousPending, (item, delayNs))
        }
        cancelledBurst?.cancel()
        if postImmediateNow {
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        } else if let work = workToSchedule {
            workspaceNotifyQueue.asyncAfter(
                deadline: .now() + .nanoseconds(Int(min(work.delayNs, UInt64(Int.max)))),
                execute: work.item
            )
        }
    }

    /// Returns true only when `rawThreadID` on `environmentID` is currently focused or actively
    /// subscribed so initial multi-host `card_changed` bursts never spam `.goatLiveThreadDidChange`
    /// for hundreds of unopened threads.
    func isThreadObservedForCardNotifications(environmentID: String, rawThreadID: String) -> Bool {
        let canonicalTargetEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: environmentID) ?? environmentID
        let matchesFocused = surfaceLock.withLock { () -> Bool in
            guard case .thread(let focusedEnv, let focusedRaw) = focusedThreadSurface else {
                return false
            }
            let canonicalFocusedEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: focusedEnv) ?? focusedEnv
            if focusedRaw == rawThreadID
                && (focusedEnv == environmentID || canonicalFocusedEnv == canonicalTargetEnv || focusedEnv.isEmpty) {
                return true
            }
            if let remote = Self.parseRemoteThreadPrefix(focusedRaw), remote.rawThreadID == rawThreadID {
                let canonicalRemote = frames.catalog.transportEnvironmentID(forLocalNodeID: remote.nodeID) ?? remote.nodeID
                if remote.nodeID == environmentID || canonicalRemote == canonicalTargetEnv {
                    return true
                }
            }
            return false
        }
        if matchesFocused { return true }
        let subscribedSnapshot: [String: Set<String>] = lock.withLock { subscribedThreadsByEnv }
        if let subs = subscribedSnapshot[environmentID], subs.contains(rawThreadID) {
            return true
        }
        if canonicalTargetEnv != environmentID,
           let subs = subscribedSnapshot[canonicalTargetEnv], subs.contains(rawThreadID) {
            return true
        }
        let directRemoteKey = "\(environmentID)::\(rawThreadID)"
        let canonicalRemoteKey = "\(canonicalTargetEnv)::\(rawThreadID)"
        for subs in subscribedSnapshot.values {
            if subs.contains(directRemoteKey) || subs.contains(canonicalRemoteKey) {
                return true
            }
            for entry in subs {
                guard let range = entry.range(of: "::"),
                      String(entry[range.upperBound...]) == rawThreadID else { continue }
                let subNode = String(entry[..<range.lowerBound])
                if (frames.catalog.transportEnvironmentID(forLocalNodeID: subNode) ?? subNode) == canonicalTargetEnv {
                    return true
                }
            }
        }
        return false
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

    /// Shared socket-promotion path for both `socketStateChanged("connected")` and `phone_hello`.
    /// Attaches the socket in Rust `HostRpcClientHandle`, replays retained subscriptions, and
    /// ensures any newly focused thread is subscribed.
    @discardableResult
    private func promoteConnectedSocket(environmentID: String, socketID: String) -> Bool {
        let resolvedSocket: String? = lock.withLock {
            let candidate = socketID.isEmpty ? (socketIDByEnv[environmentID] ?? pendingSocketIDByEnv[environmentID]) : socketID
            guard let candidate, !candidate.isEmpty else {
                connectionStatusByEnv[environmentID] = .online
                return nil
            }
            if pendingSocketIDByEnv[environmentID] == candidate {
                pendingSocketIDByEnv.removeValue(forKey: environmentID)
            }
            let previous = socketIDByEnv[environmentID]
            socketIDByEnv[environmentID] = candidate
            connectionStatusByEnv[environmentID] = .online
            invalidateOfflineShellSummaryLocked()
            workspaceStateGeneration &+= 1
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            guard previous != candidate else { return nil }
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            subscribedRemoteProvidersByEnv.removeValue(forKey: environmentID)
            return candidate
        }
        guard let sock = resolvedSocket else { return false }
        socketGovernor.confirmConnected(environmentID: environmentID, socketID: sock)
        _ = try? frames.rpcSession.attachSocket(environmentID: environmentID, socketID: sock)
        emitInitialHostSubscriptions(environmentID: environmentID, socketID: sock)
        resubscribeFocusedThreadIfNeeded(environmentID: environmentID)
        // Local bots stream via `subscribe_cards` (`bot_changed` / `cards_caught_up`); local `list_bots {}`
        // is `LocalUiOnly` on paired Pen sockets (`phone_policy.rs:178`). Only hydrate remote Pool Hubs if known.
        if hasRemotePoolHubBotsToFetch() {
            scheduleRemotePoolHubBotHydrationInBackground()
        }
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
        if !promoted { upgradeCrossMachineLaunchCardsIfNeeded(environmentID: environmentID, socketID: socketID) }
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
            guard subscribedThreadsByEnv[environmentID, default: []].insert(subscriptionKey).inserted else { return nil }
            return sock
        }
        if let socketID {
            var payload: [String: Any] = ["threadId": rawThreadID]
            if let remoteMachineWire {
                payload["machine"] = remoteMachineWire
            }
            let params = LiveGoatCoreClientProjections.encodeJSON(payload)
            do {
                try bridge.subscribeTopic(
                    socketID: socketID,
                    environmentID: environmentID,
                    topic: "subscribe_thread",
                    paramsJSON: params,
                    cursor: nil
                )
                do {
                    _ = try frames.rpcSession.registerSubscription(
                        scopeID: "\(LiveHostRpcSessionCoordinator.threadScopePrefix)\(environmentID)::\(subscriptionKey)",
                        environmentID: environmentID,
                        socketID: socketID,
                        topic: "subscribe_thread",
                        paramsJSON: params,
                        cursor: nil
                    )
                } catch {
                    GoatCoreLog.warning("registerSubscription failed env=\(environmentID) thread=\(subscriptionKey): \(error)")
                }
            } catch {
                GoatCoreLog.warning("subscribe_thread failed env=\(environmentID) thread=\(subscriptionKey): \(error)")
                lock.withLock {
                    if socketIDByEnv[environmentID] == socketID {
                        _ = subscribedThreadsByEnv[environmentID]?.remove(subscriptionKey)
                    }
                }
            }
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

    /// Waits for all queued reconnect and wake/drain work currently scheduled on `reconnectQueue` and
    /// `drainQueue` to finish (used by deterministic tests).
    func waitForDrainIdle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            reconnectQueue.async {
                self.drainQueue.async {
                    continuation.resume()
                }
            }
        }
    }

    private func runDrainLoop() {
        while true {
            let keepGoing: Bool = autoreleasepool {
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
                let (shouldNotifyWorkspace, shouldPostTerminals, more) = lock.withLock { () -> (Bool, Bool, Bool) in
                    drainBatchActive = false
                    let postWorkspace = drainPendingWorkspaceNotification
                    let postTerminals = drainPendingTerminalsNotification
                    drainPendingWorkspaceNotification = false
                    drainPendingTerminalsNotification = false
                    if remainingMore {
                        drainPending = true
                    }
                    if drainPending { return (postWorkspace, postTerminals, true) }
                    isDraining = false
                    return (postWorkspace, postTerminals, false)
                }
                // Route through the burst coalescer instead of posting synchronously so Rust
                // `ingestRawFrame` wake events never bypass the 250ms throttle during 9,622-card sync.
                if shouldNotifyWorkspace {
                    notifyWorkspaceChangedCoalesced(urgent: false)
                }
                if shouldPostTerminals {
                    NotificationCenter.default.post(name: .goatLiveTerminalsDidChange, object: nil)
                }
                return more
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
                deliverRPCResponse(
                    requestID: requestID,
                    result: .failure(
                        LiveHostRpcSessionCoordinator.mapRpcError(
                            errorCode: errorCode,
                            errorReason: nil,
                            message: errorMessage
                        )
                    )
                )
            }
        case .socketStateChanged(let envID, let socketID, let state, let detail):
            let lower = state.lowercased()
            if lower == "connected" || lower == "open" {
                promoteConnectedSocket(environmentID: envID, socketID: socketID)
                notifyWorkspaceChangedCoalesced(urgent: true)
            } else {
                let wasGovernedBeforeRelease = socketGovernor.shouldAutoReconnect(environmentID: envID)
                socketGovernor.releaseSocket(environmentID: envID, socketID: socketID)
                let closeCode = UniFFINativeClientBridge.parseSocketCloseCode(from: detail)
                let isRevoked = closeCode == 4401
                let (wasActive, wasPending, shouldRetry) = lock.withLock { () -> (Bool, Bool, Bool) in
                    let activeMatch = (socketIDByEnv[envID] == socketID || socketID.isEmpty)
                    let pendingMatch = (pendingSocketIDByEnv[envID] == socketID)
                    if pendingMatch {
                        pendingSocketIDByEnv.removeValue(forKey: envID)
                    }
                    if activeMatch {
                        socketIDByEnv.removeValue(forKey: envID)
                        subscribedThreadsByEnv.removeValue(forKey: envID)
                        subscribedRemoteProvidersByEnv.removeValue(forKey: envID)
                        lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                    }
                    guard activeMatch || pendingMatch else {
                        return (false, false, false)
                    }
                    connectionStatusByEnv[envID] = isRevoked ? .authExpired : .offline
                    invalidateOfflineShellSummaryLocked()
                    workspaceStateGeneration &+= 1
                    if isRevoked {
                        revokedEnvIDs.insert(envID)
                        reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                        reconnectTokenByEnv.removeValue(forKey: envID)
                        reconnectAttemptByEnv.removeValue(forKey: envID)
                        return (activeMatch, pendingMatch, false)
                    }
                    return (activeMatch, pendingMatch, wasGovernedBeforeRelease && pairedMachines[envID] != nil)
                }
                if wasActive || wasPending {
                    performSocketClosedTeardown(
                        environmentID: envID,
                        socketID: socketID,
                        wasActive: wasActive,
                        closeCode: closeCode,
                        isRevoked: isRevoked
                    )
                    notifyWorkspaceChangedCoalesced(urgent: true)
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
            lock.withLock { workspaceStateGeneration &+= 1 }
            notifyWorkspaceChanged()
        case .hostFrameText, .unknown:
            break
        }
    }

    /// Shared teardown for both transport disconnects and governor evictions so in-flight RPCs,
    /// RPC sessions, host-status waiters, push dedup keys, and remote pool bots never leak.
    func performSocketClosedTeardown(
        environmentID: String,
        socketID: String,
        wasActive: Bool,
        closeCode: UInt16?,
        isRevoked: Bool
    ) {
        frames.rpcSession.onSocketClosed(environmentID: environmentID, socketID: socketID, closeCode: closeCode)
        if isRevoked {
            frames.cardCursorStore.clear(environmentID: environmentID)
        }
        lock.withLock {
            _ = pushCoalesceSentSocketIDs.remove(socketID)
            if wasActive {
                _ = cachedUsageLedgerByEnv.removeValue(forKey: environmentID)
            }
        }
        guard wasActive else { return }
        presenceAndPush.clearSocket(socketID)
        frames.fleetPages.disconnect(environmentID: environmentID)
        frames.memory.clear(environmentID, socketID: socketID)
        frames.livePreview.handleDisconnected(environmentID: environmentID)
        frames.botSettings.cancelHostStatusWaiters(for: environmentID)
        frames.catalog.clearPoolOwner(for: environmentID)
        pruneStaleRemotePoolBots()
        failPendingRPCs(for: environmentID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
    }

    /// Delivers a real Rust drain response, caching into bounded `earlyRPCResponses` if it arrived pre-registration.
    func deliverRPCResponse(requestID: String, result: Result<String?, any Error>) {
        frames.rpcSession.completeExternalRequestID(requestID)
        let continuations: [CheckedContinuation<String?, any Error>] = lock.withLock {
            if let entry = pendingRPCs.removeValue(forKey: requestID) {
                return [entry.continuation]
            }
            if let flight = sharedFlightByRequestID[requestID] {
                return finishSharedFlightLocked(flight, result: result)
            }
            if earlyRPCResponses[requestID] == nil {
                earlyRPCOrder.append(requestID)
                if earlyRPCOrder.count > Self.maxEarlyResponses, let oldest = earlyRPCOrder.first {
                    earlyRPCOrder.removeFirst()
                    earlyRPCResponses.removeValue(forKey: oldest)
                }
            }
            earlyRPCResponses[requestID] = result
            return []
        }
        for continuation in continuations {
            continuation.resume(with: result)
        }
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
            let matchingKeys = inFlightReadRPCs.keys.filter { $0.environmentID == environmentID }
            for key in matchingKeys {
                if let flight = inFlightReadRPCs[key] {
                    matched.append(contentsOf: finishSharedFlightLocked(flight, result: .failure(error)))
                }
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
}
