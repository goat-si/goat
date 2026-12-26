import Foundation
#if canImport(UserNotifications)
import UserNotifications
#endif

extension LiveGoatCoreClient {
    func handlePhoneAlertFrame(environmentID: String, socketID: String, event: HostPhoneAlertEvent) {
        _ = socketID
        guard PhoneAlertDeviceSwitch.isOn() else { return }
        let (privacy, appActiveOverride, testDeliver) = lock.withLock {
            (notificationPrivacy, phoneAlertAppActiveOverrideForTesting, onPhoneAlertDeliveredForTesting)
        }
        let presence = presenceAndPush.currentPresence()
        let appActive = appActiveOverride ?? (presence.focused && presence.visible)
        // Only a push of this very computer can bring the alert instead, and only when this phone registered for it.
        let pushRegistered = presenceAndPush.isRegisteredForPush(environmentID: environmentID)
        guard PhoneAlertCoordinator.shouldShowAlert(event, appActive: appActive, pushRegistered: pushRegistered),
              // Remembered once it is shown: the copy that follows a push that failed must still come through.
              phoneAlertCoordinator.claimAlertEvent("\(environmentID)/\(event.eventID)") else {
            return
        }
        let scopedID = HostScopedThreadID.format(environmentID: environmentID, threadID: event.threadID)
        let threadTitle = frames.liveThreads().first(where: { $0.id == scopedID })?.title
        let payload = PhoneAlertCoordinator.buildPayload(
            alert: event,
            privacy: privacy,
            threadTitle: threadTitle,
            key: sealedPush.key(pairedAs: environmentID)
        )
        NotificationCenter.default.post(
            name: .goatLivePhoneAlertDidReceive,
            object: payload
        )
        if let testDeliver {
            testDeliver(payload)
            return
        }
        #if canImport(UserNotifications)
        if Bundle.main.bundleURL.pathExtension == "app" {
            let content = UNMutableNotificationContent()
            let defaults = sealedPush.sharedDefaults
            payload.presentation.apply(to: content, conversation: payload.conversation) { PhoneAlertBurst.isQuiet(defaults) }
            var info = payload.userInfo
            if content.categoryIdentifier == InteractiveNotificationActionCoordinator.needsYouApprovalCategoryIdentifier {
                let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
                if let requestID = payload.requestID,
                   let receiptID = ApprovalAlertReceipt.generateReceiptID(),
                   sealedPush.receiptLedger.record(ApprovalAlertReceipt(
                       receiptID: receiptID,
                       source: .localHostFrame,
                       notificationIdentifier: payload.identifier,
                       eventID: payload.eventID,
                       environmentID: payload.environmentID,
                       threadID: payload.threadID,
                       requestID: requestID,
                       categoryIdentifier: content.categoryIdentifier,
                       shownTitle: content.title,
                       shownSubtitle: content.subtitle,
                       shownBody: content.body,
                       issuedAtMs: nowMs,
                       expiresAtMs: nowMs + ApprovalAlertReceipt.defaultLocalTTLMs
                   )) {
                    info[ApprovalAlertReceipt.userInfoReceiptIDKey] = receiptID
                } else {
                    content.categoryIdentifier = InteractiveNotificationActionCoordinator.needsYouKindCategoryIdentifier
                }
            }
            content.userInfo = info
            let request = UNNotificationRequest(identifier: payload.identifier, content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
        }
        #endif
    }

    final class SingleShotSignal: @unchecked Sendable {
        private let lock = NSLock()
        private var signaled = false
        private var continuation: CheckedContinuation<Void, Never>?

        func signal() {
            let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                guard !signaled else { return nil }
                signaled = true
                let pending = continuation
                continuation = nil
                return pending
            }
            cont?.resume()
        }

        func wait() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let shouldResumeNow = lock.withLock { () -> Bool in
                    if signaled { return true }
                    continuation = cont
                    return false
                }
                if shouldResumeNow {
                    cont.resume()
                }
            }
        }
    }

    /// Pen-safe bot hydration entrypoint.
    ///
    /// Local `list_bots {}` (without `machine`) is always `PhoneFramePolicy::LocalUiOnly` on paired
    /// phone Pen sockets (`crates/goat2-host-ws/src/ws/phone_policy.rs:178`); local host bots arrive
    /// over `subscribe_cards` (`bot_changed` / `bot_removed` / `cards_caught_up`). This scheduler
    /// therefore never dispatches local `list_bots {}` RPCs and only hydrates valid remote Pool Hub
    /// bots (`list_bots { "machine": ... }`, exempted in `phone.rs:964-969`).
    func enqueueBotHydration(
        envIDs: [String],
        fromConnect: Bool,
        completionSignal: SingleShotSignal? = nil
    ) -> Bool {
        _ = fromConnect
        guard !envIDs.isEmpty else { return false }
        pruneStaleRemotePoolBots()
        guard hasRemotePoolHubBotsToFetch() else { return false }
        return scheduleRemotePoolHubBotHydrationInBackground(completionSignal: completionSignal)
    }

    func scheduleRemotePoolHubBotHydrationInBackground() {
        _ = scheduleRemotePoolHubBotHydrationInBackground(completionSignal: nil)
    }

    func isRemotePoolSecondary(
        environmentID: String,
        localNodeID: String?,
        botSnap: LiveGoatCoreClientBotSettingsStore.EnvironmentSnapshot? = nil
    ) -> Bool {
        let snap = botSnap ?? frames.botSettings.snapshot(for: environmentID)
        let catalogLocalNode = frames.catalog.localNodeID(forTransport: environmentID)
        func isSelfNode(_ nodeID: String) -> Bool {
            nodeID == environmentID
                || (localNodeID?.isEmpty == false && nodeID == localNodeID)
                || (catalogLocalNode?.isEmpty == false && nodeID == catalogLocalNode)
        }
        if let owner = snap.poolOwner {
            if owner.isRemoteHub { return true }
            if !isSelfNode(owner.nodeID) { return true }
        }
        if let catOwner = frames.catalog.poolOwner(for: environmentID) {
            if !isSelfNode(catOwner.nodeID) { return true }
        }
        return false
    }

    func handleHostStatusPoolOwnerUpdated(environmentID: String, owner: LivePoolOwnerRecord?) {
        pruneStaleRemotePoolBots()
        guard let owner else { return }
        let localNode = lock.withLock { pairedMachines[environmentID]?.nodeID }
        guard owner.nodeID != environmentID, owner.nodeID != localNode else { return }
        lock.withLock {
            if remotePoolHubRetryExhaustedKeyByHub[owner.nodeID] != owner.cacheRevisionKey {
                remotePoolHubRetryExhaustedKeyByHub.removeValue(forKey: owner.nodeID)
                remotePoolHubRetryAttemptByHub.removeValue(forKey: owner.nodeID)
            }
        }
        if hasRemotePoolHubBotsToFetch() {
            scheduleRemotePoolHubBotHydrationInBackground()
        }
    }

    func pruneStaleRemotePoolBots() {
        let cancelledTasks: [Task<Void, Never>] = lock.withLock {
            let activeHubs: Set<String> = Set(
                machineOrder.compactMap { envID -> String? in
                    guard socketIDByEnv[envID] != nil,
                          let owner = frames.catalog.poolOwner(for: envID) else { return nil }
                    let localNode = pairedMachines[envID]?.nodeID
                    guard owner.nodeID != envID, owner.nodeID != localNode else { return nil }
                    return owner.nodeID
                }
            )
            let previousHubCount = cachedRemotePoolBotsByHub.count
            cachedRemotePoolBotsByHub = cachedRemotePoolBotsByHub.filter { activeHubs.contains($0.key) }
            if cachedRemotePoolBotsByHub.count != previousHubCount {
                workspaceStateGeneration &+= 1
            }
            remotePoolHubRetryAttemptByHub = remotePoolHubRetryAttemptByHub.filter { activeHubs.contains($0.key) }
            remotePoolHubRetryPendingHubs = remotePoolHubRetryPendingHubs.intersection(activeHubs)
            remotePoolHubRetryExhaustedKeyByHub = remotePoolHubRetryExhaustedKeyByHub.filter { activeHubs.contains($0.key) }
            var cancelled: [Task<Void, Never>] = []
            for (hubID, task) in remotePoolHubRetryTaskByHub where !activeHubs.contains(hubID) {
                cancelled.append(task)
                remotePoolHubRetryTaskByHub.removeValue(forKey: hubID)
                remotePoolHubRetryTokenByHub.removeValue(forKey: hubID)
            }
            return cancelled
        }
        for task in cancelledTasks { task.cancel() }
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

    func isRemotePoolHubSyncPending(connectedEnvs: Set<String>, primaryEnv: String?) -> Bool {
        lock.withLock {
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connectedEnvs.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
            }
            let envsToCheck: [String]
            if let primaryEnv, connectedEnvs.contains(primaryEnv) {
                envsToCheck = [primaryEnv] + machineOrder.filter { $0 != primaryEnv && connectedEnvs.contains($0) }
            } else {
                envsToCheck = machineOrder.filter { connectedEnvs.contains($0) }
            }
            for envID in envsToCheck {
                guard let owner = frames.catalog.poolOwner(for: envID) else { continue }
                let localNode = pairedMachines[envID]?.nodeID
                guard owner.nodeID != envID, owner.nodeID != localNode,
                      !directOnlineNodes.contains(owner.nodeID) else { continue }
                let revKey = owner.cacheRevisionKey
                if cachedRemotePoolBotsByHub[owner.nodeID]?.revisionKey == revKey { continue }
                if remotePoolBotsRefreshInFlight || remotePoolHubRetryPendingHubs.contains(owner.nodeID) {
                    return true
                }
                if remotePoolHubRetryExhaustedKeyByHub[owner.nodeID] != revKey {
                    return true
                }
            }
            return false
        }
    }

    @discardableResult
    func fetchRemotePoolHubBotsIfNeeded() async -> (changed: Bool, exhausted: Bool) {
        pruneStaleRemotePoolBots()
        let candidates: [(transportEnvID: String, hubNodeID: String, hubLabel: String, revisionKey: String)] = lock.withLock {
            let connected = Set(socketIDByEnv.keys)
            var directOnlineNodes = Set<String>()
            for envID in machineOrder where connected.contains(envID) {
                directOnlineNodes.insert(envID)
                if let node = pairedMachines[envID]?.nodeID { directOnlineNodes.insert(node) }
                if let local = frames.catalog.localNodeID(forTransport: envID) { directOnlineNodes.insert(local) }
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
        var anyExhausted = false
        for candidate in candidates {
            let machineRef = (try? resolveWireMachineRef(targetEnvID: candidate.hubNodeID))
                ?? RemoteMachineWireTarget(nodeID: candidate.hubNodeID, name: candidate.hubLabel)
            let params = LiveGoatCoreClientProjections.encodeJSON(["machine": machineRef.wireObject])
            do {
                if let raw = try await performCanonicalRPC(
                    environmentID: candidate.transportEnvID,
                    method: "list_bots",
                    paramsJSON: params,
                    clientRequestID: UUID().uuidString,
                    timeoutMs: 10_000
                ) {
                    let (updated, oldTask) = lock.withLock { () -> (Bool, Task<Void, Never>?) in
                        guard socketIDByEnv[candidate.transportEnvID] != nil,
                              let currentOwner = frames.catalog.poolOwner(for: candidate.transportEnvID),
                              currentOwner.nodeID == candidate.hubNodeID,
                              currentOwner.cacheRevisionKey == candidate.revisionKey else { return (false, nil) }
                        cachedRemotePoolBotsByHub[candidate.hubNodeID] = (revisionKey: candidate.revisionKey, rawJSON: raw)
                        workspaceStateGeneration &+= 1
                        remotePoolHubRetryAttemptByHub.removeValue(forKey: candidate.hubNodeID)
                        remotePoolHubRetryPendingHubs.remove(candidate.hubNodeID)
                        remotePoolHubRetryExhaustedKeyByHub.removeValue(forKey: candidate.hubNodeID)
                        remotePoolHubRetryTokenByHub.removeValue(forKey: candidate.hubNodeID)
                        let old = remotePoolHubRetryTaskByHub.removeValue(forKey: candidate.hubNodeID)
                        return (true, old)
                    }
                    oldTask?.cancel()
                    if updated { anyUpdated = true }
                } else {
                    GoatCoreLog.warning("Remote Pool Hub list_bots returned empty payload env=\(candidate.transportEnvID) hub=\(candidate.hubNodeID)")
                    if scheduleRemotePoolHubRetry(
                        transportEnvID: candidate.transportEnvID,
                        hubNodeID: candidate.hubNodeID,
                        revisionKey: candidate.revisionKey
                    ) {
                        anyExhausted = true
                    }
                }
            } catch {
                GoatCoreLog.warning(
                    "Remote Pool Hub list_bots failed env=\(candidate.transportEnvID) hub=\(candidate.hubNodeID) rev=\(candidate.revisionKey): \(error)"
                )
                if scheduleRemotePoolHubRetry(
                    transportEnvID: candidate.transportEnvID,
                    hubNodeID: candidate.hubNodeID,
                    revisionKey: candidate.revisionKey
                ) {
                    anyExhausted = true
                }
            }
        }
        return (anyUpdated, anyExhausted)
    }

    /// Returns `true` when retry attempts are exhausted (caller notifies workspace *after* clearing
    /// `remotePoolBotsRefreshInFlight` so observers see `isBotsSyncing == false`).
    private func scheduleRemotePoolHubRetry(transportEnvID: String, hubNodeID: String, revisionKey: String) -> Bool {
        enum RetryAction {
            case scheduled(previousTask: Task<Void, Never>?)
            case exhausted(previousTask: Task<Void, Never>?)
            case ignore
        }
        let action: RetryAction = lock.withLock {
            guard socketIDByEnv[transportEnvID] != nil,
                  let currentOwner = frames.catalog.poolOwner(for: transportEnvID),
                  currentOwner.nodeID == hubNodeID,
                  currentOwner.cacheRevisionKey == revisionKey else {
                return .ignore
            }
            let attempt = remotePoolHubRetryAttemptByHub[hubNodeID] ?? 0
            guard attempt < remotePoolHubRetryDelaysNs.count else {
                remotePoolHubRetryPendingHubs.remove(hubNodeID)
                remotePoolHubRetryExhaustedKeyByHub[hubNodeID] = revisionKey
                remotePoolHubRetryTokenByHub.removeValue(forKey: hubNodeID)
                let old = remotePoolHubRetryTaskByHub.removeValue(forKey: hubNodeID)
                return .exhausted(previousTask: old)
            }
            let delayNs = remotePoolHubRetryDelaysNs[attempt]
            remotePoolHubRetryAttemptByHub[hubNodeID] = attempt + 1
            remotePoolHubRetryPendingHubs.insert(hubNodeID)
            let token = UUID()
            remotePoolHubRetryTokenByHub[hubNodeID] = token
            let old = remotePoolHubRetryTaskByHub.removeValue(forKey: hubNodeID)
            let task = Task.detached(priority: .utility) { [weak self] in
                if delayNs > 0 {
                    try? await Task.sleep(nanoseconds: delayNs)
                }
                guard let self, !Task.isCancelled else { return }
                let stillNeeded = self.lock.withLock { () -> Bool in
                    guard self.remotePoolHubRetryTokenByHub[hubNodeID] == token else { return false }
                    self.remotePoolHubRetryTokenByHub.removeValue(forKey: hubNodeID)
                    self.remotePoolHubRetryTaskByHub.removeValue(forKey: hubNodeID)
                    guard self.socketIDByEnv[transportEnvID] != nil,
                          let owner = self.frames.catalog.poolOwner(for: transportEnvID),
                          owner.nodeID == hubNodeID,
                          owner.cacheRevisionKey == revisionKey,
                          self.cachedRemotePoolBotsByHub[hubNodeID]?.revisionKey != revisionKey else {
                        self.remotePoolHubRetryPendingHubs.remove(hubNodeID)
                        return false
                    }
                    return true
                }
                if stillNeeded {
                    self.scheduleRemotePoolHubBotHydrationInBackground()
                }
            }
            remotePoolHubRetryTaskByHub[hubNodeID] = task
            return .scheduled(previousTask: old)
        }
        switch action {
        case .ignore:
            return false
        case .exhausted(let previousTask):
            previousTask?.cancel()
            return true
        case .scheduled(let previousTask):
            previousTask?.cancel()
            return false
        }
    }

    public func goatBotIsSyncing(machineID: String?) -> Bool {
        let state = botSettingsMachineSnapshot()
        guard !state.order.isEmpty else { return false }
        if !resolveBotSettingsHomeState().resolutionKnown { return true }
        let connectedEnvs = Set(state.order.filter { state.statuses[$0] == .online })
        if let targetID = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !targetID.isEmpty {
            if state.records[targetID] != nil {
                if state.statuses[targetID] == .connecting { return true }
                if connectedEnvs.contains(targetID) {
                    let snap = frames.botSettings.snapshot(for: targetID)
                    if !snap.botsSnapshotReady && lock.withLock({ cachedBotsRawJSONByEnv[targetID] == nil }) {
                        return true
                    }
                }
            } else {
                // Remote Pool Hub bot (not directly paired): still syncing while any paired host is
                // connecting or awaiting `host_status` that identifies its remote `poolOwner`.
                if state.order.contains(where: { state.statuses[$0] == .connecting }) { return true }
                if connectedEnvs.contains(where: { !frames.botSettings.snapshot(for: $0).hostStatusReceived }) {
                    return true
                }
            }
            if isRemotePoolHubSyncPending(connectedEnvs: connectedEnvs, primaryEnv: nil) {
                return true
            }
            return false
        }
        if state.order.contains(where: { state.statuses[$0] == .connecting }) { return true }
        if isRemotePoolHubSyncPending(connectedEnvs: connectedEnvs, primaryEnv: state.activeID) { return true }
        return connectedEnvs.contains { envID in
            let snap = frames.botSettings.snapshot(for: envID)
            return !snap.hostStatusReceived
                || (!snap.botsSnapshotReady && lock.withLock({ cachedBotsRawJSONByEnv[envID] == nil }))
        }
    }

    private func scheduleRemotePoolHubBotHydrationInBackground(
        completionSignal: SingleShotSignal?
    ) -> Bool {
        let startedTask = ensureRemotePoolHubHydrationTask(completionSignal: completionSignal)
        return startedTask.didStart
    }

    private func ensureRemotePoolHubHydrationTask(
        completionSignal: SingleShotSignal? = nil
    ) -> (task: Task<Void, Never>, didStart: Bool) {
        lock.withLock {
            if remotePoolBotsRefreshInFlight, let existing = remotePoolBotsRefreshTask {
                if let completionSignal {
                    Task.detached(priority: .utility) {
                        await existing.value
                        completionSignal.signal()
                    }
                }
                return (existing, false)
            }
            remotePoolBotsRefreshInFlight = true
            let task = Task.detached(priority: .utility) { [weak self] in
                defer { completionSignal?.signal() }
                guard let self else { return }
                let outcome = await self.fetchRemotePoolHubBotsIfNeeded()
                self.lock.withLock {
                    self.remotePoolBotsRefreshInFlight = false
                    self.remotePoolBotsRefreshTask = nil
                }
                if outcome.changed || outcome.exhausted {
                    self.notifyWorkspaceChanged()
                }
            }
            remotePoolBotsRefreshTask = task
            return (task, true)
        }
    }

    func scheduleBackgroundBotHydrationIfNeeded() async {
        // Local `list_bots {}` without `machine` is `LocalUiOnly` on paired phone sockets (`P0-23`);
        // local bots arrive via `subscribe_cards` (`bot_changed` / `bot_removed`). Only fetch remote
        // Pool Hub bots (`list_bots { machine }`, exempted in `phone.rs:841-846`).
        var hydrationTasks: [Task<Void, Never>] = []
        // Always prune stale remote Pool Hub bots synchronously before snapshotting so clearing
        // `poolOwner` immediately drops phantom bots, then hydrate (or join an already-in-flight
        // `host_status`-triggered fetch) with a short non-blocking grace window.
        pruneStaleRemotePoolBots()
        let inFlightTask = lock.withLock { remotePoolBotsRefreshInFlight ? remotePoolBotsRefreshTask : nil }
        if let inFlightTask {
            hydrationTasks.append(inFlightTask)
        } else if hasRemotePoolHubBotsToFetch() {
            hydrationTasks.append(ensureRemotePoolHubHydrationTask().task)
        }
        if !hydrationTasks.isEmpty {
            let pendingTasks = hydrationTasks
            let graceNs = lock.withLock { botHydrationGraceNanoseconds }
            let signal = SingleShotSignal()
            // True non-blocking race: returns as soon as either all fast/LAN hydration tasks finish
            // or the grace timer expires, while slow WAN RPCs continue in background and notify on completion.
            let timerTask = Task.detached(priority: .utility) {
                if graceNs > 0 {
                    try? await Task.sleep(nanoseconds: graceNs)
                }
                signal.signal()
            }
            Task.detached(priority: .utility) {
                for task in pendingTasks {
                    await task.value
                }
                timerTask.cancel()
                signal.signal()
            }
            await withTaskCancellationHandler {
                await signal.wait()
            } onCancel: {
                timerTask.cancel()
                signal.signal()
            }
        }
    }

    // MARK: - Extended Runtime Frame Forwarding (`P0-10`, `P0-11`)

    func forwardExtendedRuntimeFrames(
        environmentID: String,
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil
    ) {
        guard let root = preParsedRoot ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let frameType = root["type"] as? String else {
            return
        }
        switch frameType {
        case "thread_caught_up":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty,
               let folded = root["foldedTurns"] as? [[String: Any]], !folded.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedEnv = (targetEnv?.isEmpty == false ? targetEnv! : environmentID)
                let scoped = HostScopedThreadID.format(environmentID: resolvedEnv, threadID: rawThreadID)
                historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: folded)
                if let remoteNode = targetEnv, !remoteNode.isEmpty, remoteNode != environmentID {
                    let remoteScoped = HostScopedThreadID.format(
                        environmentID: environmentID,
                        threadID: "goat2-remote:\(remoteNode):\(rawThreadID)"
                    )
                    historyPages.recordFoldedTurns(scopedThreadID: remoteScoped, foldedTurns: folded)
                }
            }
        case "item_started", "pull_request_changed", "pull_request_refreshes":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
        default:
            break
        }
    }
}
