import Foundation
import ObjectiveC
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Foreground & background lifecycle hook implemented by `LiveGoatCoreClient` (and safely forwarded
/// through `CutoverGatedGoatCoreClient` / `DeferredLiveGoatCoreClient` without bypassing Keychain cutover).
public protocol LiveReconnectLifecycleClient: AnyObject, Sendable {
    func handleSceneDidBecomeActive()
    func handleSceneDidEnterBackground()
    /// A person asked for fresh data: redial what is down and replace what is stuck, then wait briefly for the result.
    func forceReconnectAndRefresh() async
}

public extension LiveReconnectLifecycleClient {
    func handleSceneDidEnterBackground() {}
    func forceReconnectAndRefresh() async {}
}

private enum LiveConnectionRecoveryAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
}

/// Recovery of a machine that stopped, updated or restarted, without relaunching the app: a heartbeat for sockets that
/// went silent, a manual refresh that redials, Pen refusals that pass on their own, and relayed threads whose machine
/// came back.
extension LiveGoatCoreClient {
    /// Pen's refusal: GOAT on that machine ended this phone's session, or refused its dial.
    private static let penRefusedCode: UInt16 = 4401
    /// The relay's: this account used up its data.
    static let relayDataCapCode: UInt16 = 4430
    /// The one refusal only pairing again can end: GOAT there no longer lists this phone.
    private static let unlistedRefusal = "unlisted"
    private static let unregisteredRefusal = "unregistered"
    /// RN PEN_UNREGISTERED_RECHECK_MS (packages/client-runtime/src/goat2/session.ts).
    private static let unregisteredRecheckSeconds: TimeInterval = 5

    /// Must not be read while holding `lock`.
    var connectionRecovery: LiveConnectionRecoveryState {
        lock.withLock {
            if let existing = objc_getAssociatedObject(self, &LiveConnectionRecoveryAssociation.key) as? LiveConnectionRecoveryState { return existing }
            let created = LiveConnectionRecoveryState()
            objc_setAssociatedObject(self, &LiveConnectionRecoveryAssociation.key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }

    // MARK: - Dial preparation

    /// Also runs while the client is deallocated, so it only ends what exists and never creates state.
    func stopConnectionRecovery() {
        let existing = lock.withLock { objc_getAssociatedObject(self, &LiveConnectionRecoveryAssociation.key) as? LiveConnectionRecoveryState }
        existing?.cancelEverything()
    }

    /// Runs before every dial: a new socket starts with no refusal latched in Rust and no retry left from the old one.
    func prepareRecoveryForDial(environmentID: String) {
        let state = connectionRecovery
        if state.claimHookInstall() {
            frames.onHostFrameRouted = { [weak self] event in
                // A keepalive says nothing about whether the host still answers.
                if event.kind != .ping { state.noteInbound(environmentID: event.environmentID, socketID: event.socketID) }
                self?.followRoutedFrame(event, state: state)
            }
            bridge.setSocketCloseDetailHandler { envID, socketID, code, _, refusalReason in
                state.recordClose(environmentID: envID, .init(socketID: socketID, code: code, refusalReason: refusalReason))
            }
        }
        state.forgetThreads(environmentID: environmentID)
        clearRustRevocation(environmentID: environmentID)
        armConnectionHeartbeatIfNeeded()
    }

    /// The Rust core latches every 4401 of a live session and then refuses to attach the next socket.
    private func clearRustRevocation(environmentID: String) {
        if let override = connectionRecovery.clearRevocationOverride { return override(environmentID) }
        #if canImport(GoatClientCore)
        _ = try? (bridge as? UniFFINativeClientBridge)?.handle.rpc().clearRevocation(environmentId: environmentID)
        #endif
    }

    // MARK: - Heartbeat

    func armConnectionHeartbeatIfNeeded() {
        guard !isEffectivelyBackgrounded(), !isNetworkMarkedOffline else { return }
        connectionRecovery.armHeartbeat { [weak self] generation, delay in
            let item = DispatchWorkItem { [weak self] in self?.runConnectionHeartbeat(generation: generation) }
            self?.reconnectQueue.asyncAfter(deadline: .now() + delay, execute: item)
            return item
        }
    }

    /// Pen notices a dead direct link only after a minute, and on a relay it hears the relay rather than the host.
    private func runConnectionHeartbeat(generation: UInt64) {
        let state = connectionRecovery
        guard state.consumeHeartbeat(generation: generation), !isEffectivelyBackgrounded(), !isNetworkMarkedOffline else { return }
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        let evicted = evictStalledPendingDials(nowMs: nowMs)
        if !evicted.isEmpty, lock.withLock({ socketIDByEnv.isEmpty }) { resetPenPathsForRoaming(reason: "stalled-dial") }
        for entry in evicted where entry.wasGoverned { scheduleReconnectBackoff(for: entry.environmentID) }
        // Only returns the home machine when it has no socket, dial or timer left to bring it back.
        connectMachinesWithStagger(governedHomeMachineForAutoConnect(), immediateWaveSize: 1)
        let intervals = state.currentIntervals
        let silentSince = DispatchTime.now().uptimeNanoseconds &- UInt64(intervals.heartbeat * 1_000_000_000)
        probeConnectedSocketsOnReconnectQueue(reason: "heartbeat", timeout: intervals.heartbeatProbeTimeout) {
            isProbing(environmentID: $0, socketID: $1) || state.heard(environmentID: $0, socketID: $1, sinceNs: silentSince)
        }
        if lock.withLock({ !pairedMachines.isEmpty }) { armConnectionHeartbeatIfNeeded() }
    }

    // MARK: - Manual refresh

    /// Pull-to-refresh: redials every machine that is down without waiting for its backoff, replaces a stuck dial, and
    /// replaces a socket that does not answer. A socket that answers is kept, with the turns and calls it carries.
    public func forceReconnectAndRefresh() async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            reconnectQueue.async { self.beginManualRecovery(); done.resume() }
        }
        let state = connectionRecovery, id = UUID()
        let deadline = DispatchWorkItem { state.resumeSettleWaiter(id) }
        reconnectQueue.asyncAfter(deadline: .now() + state.currentIntervals.settleDeadline, execute: deadline)
        await withTaskCancellationHandler {
            await withCheckedContinuation { (waiter: CheckedContinuation<Void, Never>) in
                state.addSettleWaiter(id, waiter)
                if Task.isCancelled { state.resumeSettleWaiter(id) } else { signalRecoveryProgress() }
            }
        } onCancel: {
            state.resumeSettleWaiter(id)
        }
        deadline.cancel()
    }

    private func beginManualRecovery() {
        let reason = Self.manualRefreshReason
        if bridge is any NativeSupervisorBridgeProtocol {
            _ = socketGovernor.resetHubFailoverFailures(nowMs: UInt64(max(0, Date().timeIntervalSince1970 * 1000.0)))
        }
        resetPenPathsForRoaming(reason: reason)
        releasePassingRefusals()
        // Before the redials: a socket they open is fresh and needs no probe.
        probeConnectedSocketsOnReconnectQueue(reason: reason)
        cancelAllPendingDialsForFreshRace(reason: reason, minimumAge: connectionRecovery.currentIntervals.freshDialGrace)
        retryOfflineMachinesOnReconnectQueue(reason: reason)
        for due in connectionRecovery.takeWaitingThreadRetries(nodeID: nil) {
            resumeThread(environmentID: due.environmentID, key: due.key)
        }
        armForegroundReconnectWatchdogIfNeeded()
        armConnectionHeartbeatIfNeeded()
        notifyWorkspaceChanged()
    }

    /// Lets a waiting manual refresh go once no dial and no probe is in flight.
    func signalRecoveryProgress() {
        let state = connectionRecovery
        guard state.hasSettleWaiters else { return }
        reconnectQueue.async { [weak self] in
            guard let self else { return state.resumeSettleWaiters() }
            if !self.hasLivenessProbeInFlight, self.lock.withLock({ self.pendingSocketIDByEnv.isEmpty }) { state.resumeSettleWaiters() }
        }
    }

    // MARK: - Pen refusals (4401)

    /// The close code to act on. Pen also ends sessions and refuses dials with 4401 while GOAT on the machine updates or
    /// restarts; only the reason "unlisted" means this phone was removed. Every other 4401 reads as a lost connection.
    func effectiveSocketCloseCode(environmentID: String, socketID: String, detail: String?) -> UInt16? {
        guard let code = UniFFINativeClientBridge.parseSocketCloseCode(from: detail) else { return nil }
        let state = connectionRecovery
        let recorded = state.lastClose(environmentID: environmentID).flatMap { $0.socketID == socketID ? $0.refusalReason : nil }
        // Rust stores the reason before it publishes the state change; its listener may still be on the way.
        let managed = (try? (bridge as? any NativeShellStoreR18ABridge)?.managedSocketInfo(socketID: socketID))?.refusalReason
        let reason = managed ?? Self.refusalReason(from: detail) ?? recorded
        state.recordClose(environmentID: environmentID, .init(socketID: socketID, code: code, refusalReason: reason))
        guard code == Self.penRefusedCode else { return code }
        return reason == Self.unlistedRefusal ? code : 1006
    }

    private static func refusalReason(from detail: String?) -> String? {
        detail?.split(whereSeparator: { $0.isWhitespace || $0 == "," || $0 == ";" })
            .first { $0.hasPrefix("refusalReason=") }.map { String($0.dropFirst("refusalReason=".count)) }
    }

    /// Unblocks machines whose last close was a passing refusal. A machine that removed this phone, or that Notes marked
    /// as revoked, stays blocked.
    func releasePassingRefusals() {
        for envID in lock.withLock({ Array(revokedEnvIDs) }) {
            guard let close = connectionRecovery.lastClose(environmentID: envID), close.code == Self.penRefusedCode,
                  close.refusalReason != Self.unlistedRefusal,
                  (try? GoatNotesOutboxStore.forClient(self).isRevokedEnv(environmentID: envID)) != true else { continue }
            lock.withLock {
                revokedEnvIDs.remove(envID)
                if socketIDByEnv[envID] == nil { connectionStatusByEnv[envID] = .offline }
                invalidateOfflineShellSummaryLocked(); workspaceStateGeneration &+= 1
            }
            GoatCoreLog.info("Pen refusal was temporary; redialing env=\(envID) reason=\(close.refusalReason ?? "none")")
        }
    }

    /// GOAT on the machine is restarting: ask again soon instead of climbing to the full backoff.
    func reconnectDelayCap(environmentID: String) -> TimeInterval {
        connectionRecovery.lastClose(environmentID: environmentID)?.refusalReason == Self.unregisteredRefusal
            ? min(reconnectMaxDelaySeconds, Self.unregisteredRecheckSeconds) : reconnectMaxDelaySeconds
    }

    // MARK: - The relay's data cap (4430)

    /// Every dial asks here first. Nil means not now. A dial that comes too early leaves a single timer for the end of the wait.
    func demandAfterDataCap(environmentID: String, demand: LiveMobileSocketGovernor.Demand) -> LiveMobileSocketGovernor.Demand? {
        let state = connectionRecovery
        if let remaining = state.dataCapRemaining(environmentID: environmentID) {
            if demand == .explicitDirect { state.noteAskedDuringDataCap(environmentID: environmentID) }
            armTimerAfterDataCap(environmentID: environmentID, remaining: remaining)
            return nil
        }
        guard let isAsked = state.takeEndedDataCap(environmentID: environmentID), demand != .explicitDirect else { return demand }
        // The close gave up the direct slot. What the person looks at takes it back, anything else only when it is free.
        if focusedThreadTarget()?.transportEnvironmentID == environmentID {
            return socketGovernor.currentDirectEnvironmentID == nil ? .directIfFree : .explicitDirect
        }
        return isAsked || socketGovernor.isFocusedEnvironment(environmentID) ? .directIfFree : demand
    }

    private func armTimerAfterDataCap(environmentID: String, remaining: TimeInterval) {
        guard !isEffectivelyBackgrounded() else { return }
        let timer = lock.withLock { () -> DispatchWorkItem? in
            guard pairedMachines[environmentID] != nil, !revokedEnvIDs.contains(environmentID),
                  socketIDByEnv[environmentID] == nil, pendingSocketIDByEnv[environmentID] == nil else { return nil }
            return replaceReconnectTimerLocked(environmentID: environmentID, attempt: reconnectAttemptByEnv[environmentID] ?? 1)
        }
        if let timer { reconnectQueue.asyncAfter(deadline: .now() + remaining, execute: timer) }
    }

    // MARK: - Relayed machines

    /// After a frame is applied (RN followRemoteThreadRecovery, packages/goat2-client/src/hostClient/frames.ts).
    private func followRoutedFrame(_ event: NormalizedHostFrameEvent, state: LiveConnectionRecoveryState) {
        let envID = event.environmentID
        switch event.kind {
        case .error:
            guard let code = event.errorCode, !Self.errorsOfOpenFeeds.contains(code), event.reqID == nil, let subID = event.subID else { return }
            let message = event.errorMessage ?? ""
            reconnectQueue.async { [weak self] in
                self?.handleThreadFeedEnded(environmentID: envID, socketID: event.socketID, subID: subID, code: code, message: message)
            }
        case .threadCaughtUp:
            guard let threadID = event.threadID else { return }
            state.noteThreadLive(environmentID: envID, key: Self.threadKey(threadID: threadID, event: event), subID: event.subID)
        case .threadReset:
            // The host ends the feed of a deleted thread with this frame and no error (goat2-host-ws replay.rs do_replay).
            guard let threadID = event.threadID,
                  LiveGoatCoreClientProjections.parseJSONObject(event.rawJSON)?["reason"] as? String == "thread_missing" else { return }
            let key = Self.threadKey(threadID: threadID, event: event)
            reconnectQueue.async { [weak self] in
                self?.handleThreadMissing(environmentID: envID, socketID: event.socketID, subID: event.subID, key: key)
            }
        case .cardsReset:
            guard let nodeID = event.machineNodeID, nodeID != envID else { return }
            reconnectQueue.async { [weak self] in self?.handleRelayedMachineBack(nodeID: nodeID) }
        case .fleet, .fleetSummary, .fleetDelta:
            let online = Set(frames.catalog.liveFleetPeers().filter { $0.transportEnvironmentID == envID && $0.isOnline && $0.isEnabled }.map(\.nodeID))
            let back = state.peersBackOnline(environmentID: envID, online: online)
            guard !back.isEmpty else { return }
            reconnectQueue.async { [weak self] in back.forEach { self?.handleRelayedMachineBack(nodeID: $0) } }
        default:
            return
        }
    }

    /// The host reports these on a thread's subscription and keeps it open: one line was too long to send, and the owners of the
    /// thread's browser tabs are read again (goat2-host-ws thread_feed.rs, remote_thread.rs deliver).
    private static let errorsOfOpenFeeds: Set<String> = ["payload_too_large", "owner_stream_lagged"]
    /// Failures that pass on their own. The hub stops redialing a machine after three attempts (remote_thread.rs REDIAL_BACKOFF).
    private static let passingFeedErrors: Set<String> = ["remote_unreachable", "store_error"]
    private static let outdatedMachine = "remote_outdated"

    private static func threadKey(threadID: String, event: NormalizedHostFrameEvent) -> String {
        threadSubscriptionKey(rawThreadID: threadID, remoteNodeID: event.machineNodeID.flatMap { $0 == event.environmentID ? nil : $0 })
    }

    /// The host ended a subscription. Its thread subscribes again after a backoff if it is still on screen and the reason can
    /// pass. Otherwise it waits for the person to open it again, for its machine to come back, or for a new connection.
    private func handleThreadFeedEnded(environmentID: String, socketID: String, subID: String, code: String, message: String) {
        // Told after the lock is released: a screen may wait for it on the main thread.
        var outdated: [String] = []
        defer { outdated.forEach { notifyThreadOfKey($0, environmentID: environmentID) } }
        // The thread must not be opened anew between finding it and forgetting its feed.
        threadOpens.subscriptionOrder.lock()
        defer { threadOpens.subscriptionOrder.unlock() }
        guard let subscribed: Set<String> = lock.withLock({
            socketIDByEnv[environmentID] == socketID ? subscribedThreadsByEnv[environmentID] ?? [] : nil
        }) else { return }
        let keys = endedThreads(environmentID: environmentID, socketID: socketID, subID: subID, code: code, message: message, subscribed: subscribed)
        if !keys.isEmpty || code == "remote_unreachable" { forgetRustSubscription(subID) }
        let state = connectionRecovery
        for key in keys {
            let nodeID = Self.relayedThreadParts(key).nodeID
            forgetEndedThread(environmentID: environmentID, key: key)
            guard Self.passingFeedErrors.contains(code) else {
                state.noteThreadRefused(environmentID: environmentID, key: key, nodeID: nodeID)
                // The page read says what is wrong with the machine.
                if code == Self.outdatedMachine { outdated.append(key) }
                continue
            }
            state.scheduleThreadRetry(environmentID: environmentID, key: key, nodeID: nodeID) { token, delay in
                let item = DispatchWorkItem { [weak self] in
                    guard state.consumeThreadRetry(environmentID: environmentID, key: key, token: token) else { return }
                    self?.resumeThread(environmentID: environmentID, key: key)
                }
                reconnectQueue.asyncAfter(deadline: .now() + delay, execute: item)
                return item
            }
        }
    }

    /// The frame itself makes the screen read the thread again, and that read says that the thread is gone. A bot chat subscribes
    /// before it reads, which would bring the same frame again, so the thread waits until it is opened.
    private func handleThreadMissing(environmentID: String, socketID: String, subID: String?, key: String) {
        threadOpens.subscriptionOrder.lock()
        defer { threadOpens.subscriptionOrder.unlock() }
        guard lock.withLock({ socketIDByEnv[environmentID] == socketID && subscribedThreadsByEnv[environmentID]?.contains(key) == true }) else { return }
        if let current = threadStreams.subID(environmentID: environmentID, key: key, socketID: socketID) {
            guard subID == nil || subID == current else { return }
            forgetRustSubscription(current)
        }
        connectionRecovery.forgetThread(environmentID: environmentID, key: key)
        forgetEndedThread(environmentID: environmentID, key: key)
        connectionRecovery.noteThreadRefused(environmentID: environmentID, key: key, nodeID: Self.relayedThreadParts(key).nodeID)
    }

    private func forgetEndedThread(environmentID: String, key: String) {
        lock.withLock { _ = subscribedThreadsByEnv[environmentID]?.remove(key) }
        forgetThreadFeed(environmentID: environmentID, key: key)
    }

    /// The error names its subscription, which is known when the bridge names feeds as they open, and else once the thread
    /// caught up. Before that a machine's failure belongs to one of the relayed threads still waiting, narrowed to the machine
    /// the hub's message starts with when that names one of them. Any other failure may be another kind of feed's.
    private func endedThreads(
        environmentID: String, socketID: String, subID: String, code: String, message: String, subscribed: Set<String>
    ) -> [String] {
        let state = connectionRecovery, streams = threadStreams
        let live = state.takeLiveThread(environmentID: environmentID, subID: subID)
        if let known = streams.key(subID: subID, environmentID: environmentID, socketID: socketID) ?? live {
            return subscribed.contains(known) ? [known] : []
        }
        guard code == "remote_unreachable" || code == Self.outdatedMachine else { return [] }
        let waiting = subscribed.filter {
            $0.contains("::") && !state.isThreadLive(environmentID: environmentID, key: $0)
                && streams.subID(environmentID: environmentID, key: $0, socketID: socketID) == nil
        }
        let named = waiting.filter {
            guard let label = frames.catalog.fleetPeer(nodeID: Self.relayedThreadParts($0).nodeID)?.label else { return false }
            return message.hasPrefix("\(label) ")
        }
        if !named.isEmpty { return Array(named) }
        // A refusal is not tried again, so a guess must not hit a thread it does not belong to.
        return code == "remote_unreachable" || waiting.count == 1 ? Array(waiting) : []
    }

    private static func relayedThreadParts(_ key: String) -> (nodeID: String, threadID: String) {
        guard let range = key.range(of: "::") else { return ("", key) }
        return (String(key[..<range.lowerBound]), String(key[range.upperBound...]))
    }

    /// The host already ended it. Without this each retry would leave one more record in the Rust core.
    private func forgetRustSubscription(_ subID: String) {
        #if canImport(GoatClientCore)
        _ = try? (bridge as? UniFFINativeClientBridge)?.handle.rpc().unsubscribe(subscriptionId: subID)
        #endif
    }

    private func resumeThread(environmentID: String, key: String) {
        guard !isEffectivelyBackgrounded(),
              lock.withLock({ subscribedThreadsByEnv[environmentID]?.contains(key) != true }) else { return }
        if let target = focusedThreadTarget(), target.transportEnvironmentID == environmentID, target.subscriptionKey == key {
            resubscribeFocusedThreadIfNeeded(environmentID: environmentID)
        } else {
            // A bot chat on screen reloads on this and subscribes again. Nothing listens for a thread that is not shown.
            notifyThreadOfKey(key, environmentID: environmentID)
        }
    }

    private func notifyThreadOfKey(_ key: String, environmentID: String) {
        let thread = Self.relayedThreadParts(key)
        notifyThreadChanged(environmentID: thread.nodeID.isEmpty ? environmentID : thread.nodeID, rawThreadID: thread.threadID)
    }

    private func handleRelayedMachineBack(nodeID: String) {
        for due in connectionRecovery.takeWaitingThreadRetries(nodeID: nodeID) {
            resumeThread(environmentID: due.environmentID, key: due.key)
        }
        // The same machine may also be paired directly and waiting for its own backoff.
        guard !isEffectivelyBackgrounded(), let record: PersistedPairedMachineRecord = lock.withLock({
            pairedMachines.values.first {
                ($0.environmentID == nodeID || $0.nodeID == nodeID) && !revokedEnvIDs.contains($0.environmentID)
                    && socketIDByEnv[$0.environmentID] == nil && pendingSocketIDByEnv[$0.environmentID] == nil
            }
        }), socketGovernor.shouldAutoReconnect(environmentID: record.environmentID) else { return }
        resetReconnectBackoff(for: record.environmentID)
        _ = try? connectMachineSocket(record)
    }

    // MARK: - Tests

    func setConnectionRecoveryIntervalsForTesting(
        heartbeat: TimeInterval? = nil, heartbeatProbeTimeout: TimeInterval? = nil, freshDialGrace: TimeInterval? = nil,
        settleDeadline: TimeInterval? = nil, threadRetryBase: TimeInterval? = nil
    ) {
        connectionRecovery.updateIntervals {
            if let heartbeat { $0.heartbeat = heartbeat }
            if let heartbeatProbeTimeout { $0.heartbeatProbeTimeout = heartbeatProbeTimeout }
            if let freshDialGrace { $0.freshDialGrace = freshDialGrace }
            if let settleDeadline { $0.settleDeadline = settleDeadline }
            if let threadRetryBase { $0.threadRetryBase = threadRetryBase }
        }
    }

    func setRevocationClearerForTesting(_ clearer: @escaping @Sendable (String) -> Void) { connectionRecovery.setClearRevocationOverride(clearer) }
    var hasConnectionHeartbeatForTesting: Bool { connectionRecovery.hasHeartbeat }
}

extension CutoverGatedGoatCoreClient: LiveReconnectLifecycleClient {
    public func handleSceneDidBecomeActive() {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
    }

    public func handleSceneDidEnterBackground() {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LiveReconnectLifecycleClient)?.handleSceneDidEnterBackground()
    }

    public func forceReconnectAndRefresh() async {
        guard cutoverGate.allowsClientStartupSync else { return }
        await (underlying as? any LiveReconnectLifecycleClient)?.forceReconnectAndRefresh()
    }
}

extension DeferredLiveGoatCoreClient {
    func handleSceneDidEnterBackground() {
        (resolvedClientIfReady() as? any LiveReconnectLifecycleClient)?.handleSceneDidEnterBackground()
    }

    func forceReconnectAndRefresh() async {
        await (resolvedClientIfReady() as? any LiveReconnectLifecycleClient)?.forceReconnectAndRefresh()
    }
}

extension WorkspaceViewModel {
    /// Pull-to-refresh runs this before its refresh. `refresh()` also runs on every live change and after each list
    /// action, so it must never redial.
    func recoverConnections() async {
        await (client as? any LiveReconnectLifecycleClient)?.forceReconnectAndRefresh()
    }

    func forceReconnectAndRefresh() async {
        await recoverConnections()
        await refresh()
    }
}
