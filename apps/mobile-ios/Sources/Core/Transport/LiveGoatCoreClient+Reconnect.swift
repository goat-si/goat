import Foundation
import ObjectiveC
#if canImport(Network)
import Network
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Foreground & background lifecycle hook implemented by `LiveGoatCoreClient` (and safely forwarded
/// through `CutoverGatedGoatCoreClient` / `DeferredLiveGoatCoreClient` without bypassing Keychain cutover)
/// so returning to the foreground immediately resets roaming paths, probes surviving sockets, and retries
/// offline paired machines while backgrounding suppresses automatic redials.
public protocol LiveReconnectLifecycleClient: AnyObject, Sendable {
    func handleSceneDidBecomeActive()
    func handleSceneDidEnterBackground()
}

public extension LiveReconnectLifecycleClient {
    func handleSceneDidEnterBackground() {}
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
}

extension DeferredLiveGoatCoreClient {
    func handleSceneDidEnterBackground() {
        (resolvedClientIfReady() as? any LiveReconnectLifecycleClient)?.handleSceneDidEnterBackground()
    }
}

/// Per-client roaming, background suppression, and foreground zombie-probe state stored via
/// associated object so `LiveGoatCoreClient.swift` stays untouched and releases automatically on `deinit`.
private final class LiveReconnectRoamingState: @unchecked Sendable {
    static let defaultForegroundProbeTimeoutSeconds: TimeInterval = 3.0
    static let shortBackgroundProbeThresholdSeconds: TimeInterval = 30.0

    struct ActiveProbe {
        let subID: String
        let socketID: String
        let timeoutItem: DispatchWorkItem
    }

    private let lock = NSLock()
    private var isBackgrounded = false
    /// When `handleSceneDidBecomeActive()` runs before `GoatAppRootView.reportPresence(for: .active)`
    /// flips `presenceAndPush.currentPresence().visible` back to `true`, ignore that stale `false`
    /// until presence observes `visible == true` again or `handleSceneDidEnterBackground()` fires (`P0-1`).
    private var ignoreStaleHiddenPresence = false
    private var backgroundEnteredAt: Date?
    private var needsRoamingRecoveryOnForeground = false
    private var needsDirectUpgradeOnForeground = false
    private var probeSequence: UInt64 = 0
    private var probeTimeoutSeconds: TimeInterval = LiveReconnectRoamingState.defaultForegroundProbeTimeoutSeconds
    private var activeProbesByEnv: [String: ActiveProbe] = [:]
    private var backgroundObserver: (any NSObjectProtocol)?

    var backgrounded: Bool { lock.withLock { isBackgrounded } }
    var foregroundProbeTimeoutSeconds: TimeInterval { lock.withLock { probeTimeoutSeconds } }
    var hasActiveProbes: Bool { lock.withLock { !activeProbesByEnv.isEmpty } }

    func isEffectivelyBackgrounded(presenceVisible: Bool) -> Bool {
        lock.withLock {
            if isBackgrounded { return true }
            if presenceVisible {
                ignoreStaleHiddenPresence = false
                return false
            }
            return !ignoreStaleHiddenPresence
        }
    }

    func setForegroundProbeTimeout(_ seconds: TimeInterval) {
        lock.withLock { probeTimeoutSeconds = max(0.01, seconds) }
    }

    func markEnteredBackground(now: Date = Date()) -> [ActiveProbe] {
        lock.withLock {
            isBackgrounded = true
            ignoreStaleHiddenPresence = false
            if backgroundEnteredAt == nil {
                backgroundEnteredAt = now
            }
            let cancelled = Array(activeProbesByEnv.values)
            activeProbesByEnv.removeAll()
            return cancelled
        }
    }

    func markNetworkChangedWhileBackgrounded(isExpensive: Bool?) {
        lock.withLock {
            needsRoamingRecoveryOnForeground = true
            if isExpensive == false {
                needsDirectUpgradeOnForeground = true
            }
        }
    }

    func markBecameActive(now: Date = Date(), presenceWasHidden: Bool) -> (wasBackgrounded: Bool, backgroundDuration: TimeInterval?, hadPendingRoamingRecovery: Bool, hadPendingDirectUpgrade: Bool) {
        lock.withLock {
            let wasBg = isBackgrounded || (presenceWasHidden && !ignoreStaleHiddenPresence)
            let duration = backgroundEnteredAt.map { max(0, now.timeIntervalSince($0)) }
            let hadRoaming = needsRoamingRecoveryOnForeground
            let hadDirectUpgrade = needsDirectUpgradeOnForeground
            isBackgrounded = false
            ignoreStaleHiddenPresence = presenceWasHidden
            backgroundEnteredAt = nil
            needsRoamingRecoveryOnForeground = false
            needsDirectUpgradeOnForeground = false
            return (wasBg, duration, hadRoaming, hadDirectUpgrade)
        }
    }

    func nextProbeSubID(environmentID: String) -> String {
        lock.withLock {
            probeSequence &+= 1
            return "probe-fg-\(environmentID)-\(probeSequence)"
        }
    }

    func installProbe(environmentID: String, probe: ActiveProbe) -> ActiveProbe? {
        lock.withLock {
            let previous = activeProbesByEnv[environmentID]
            activeProbesByEnv[environmentID] = probe
            return previous
        }
    }

    func takeProbe(environmentID: String, subID: String) -> ActiveProbe? {
        lock.withLock {
            guard let current = activeProbesByEnv[environmentID], current.subID == subID else {
                return nil
            }
            activeProbesByEnv.removeValue(forKey: environmentID)
            return current
        }
    }

    func cancelAllProbes() -> [ActiveProbe] {
        lock.withLock {
            let all = Array(activeProbesByEnv.values)
            activeProbesByEnv.removeAll()
            return all
        }
    }

    func setBackgroundObserver(_ observer: (any NSObjectProtocol)?) -> (any NSObjectProtocol)? {
        lock.withLock {
            let previous = backgroundObserver
            backgroundObserver = observer
            return previous
        }
    }
}

private enum LiveReconnectRoamingAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0

    static func existingState(for client: LiveGoatCoreClient) -> LiveReconnectRoamingState? {
        client.lock.withLock {
            objc_getAssociatedObject(client, &key) as? LiveReconnectRoamingState
        }
    }

    static func state(for client: LiveGoatCoreClient) -> LiveReconnectRoamingState {
        client.lock.withLock {
            if let existing = objc_getAssociatedObject(client, &key) as? LiveReconnectRoamingState {
                return existing
            }
            let created = LiveReconnectRoamingState()
            objc_setAssociatedObject(client, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

extension LiveGoatCoreClient: LiveReconnectLifecycleClient {
    private var roamingState: LiveReconnectRoamingState {
        LiveReconnectRoamingAssociation.state(for: self)
    }

    private func isEffectivelyBackgrounded() -> Bool {
        roamingState.isEffectivelyBackgrounded(presenceVisible: presenceAndPush.currentPresence().visible)
    }

    func setForegroundProbeTimeoutForTesting(_ seconds: TimeInterval) {
        roamingState.setForegroundProbeTimeout(seconds)
    }

    var hasActiveForegroundProbeForTesting: Bool {
        roamingState.hasActiveProbes
    }

    private func resetPenPathsForRoaming(reason: String) {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        roaming.penForgetPaths()
        let retired = roaming.penRetireTunnels()
        roaming.noteDirectHintNetworkChanged()
        GoatCoreLog.info("Pen roaming path reset reason=\(reason) retiredTunnelSets=\(retired)")
    }

    /// Cancels a superseded pending dial via Rust `PenTransportManager.cancelOpen(socketId:generation:)`
    /// when available, falling back to `closeManagedSocket` for bridges without `PenRoamingBridgeProtocol`.
    @discardableResult
    func cancelSupersededPendingDial(socketID: String, generation: UInt64, reason: String = "superseded-pending") -> Bool {
        if let roaming = bridge as? any PenRoamingBridgeProtocol {
            return roaming.cancelPendingSocketOpen(socketID: socketID, generation: generation)
        }
        bridge.closeManagedSocket(socketID: socketID, reason: reason)
        return true
    }

    public func handleSceneDidEnterBackground() {
        let cancelledProbes = roamingState.markEnteredBackground()
        cancelProbeEntries(cancelledProbes)
        let pendingTimers: [DispatchWorkItem] = lock.withLock {
            let items = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll()
            reconnectTokenByEnv.removeAll()
            return items
        }
        for item in pendingTimers {
            item.cancel()
        }
        GoatCoreLog.info("Entered background; suppressed pending reconnect timers count=\(pendingTimers.count)")
    }

    public func handleSceneDidBecomeActive() {
        let presenceWasHidden = !presenceAndPush.currentPresence().visible
        let resume = roamingState.markBecameActive(presenceWasHidden: presenceWasHidden)
        resetPenPathsForRoaming(reason: "foreground")

        reconnectQueue.async { [weak self] in
            guard let self else { return }
            self.cancelAllPendingDialsForFreshRace(reason: "foreground-roam")
            if resume.hadPendingDirectUpgrade {
                self.recycleRelaySocketsForDirectRace()
            }
            self.retryOfflineMachinesOnReconnectQueue(reason: "foreground")

            // Probe any sockets that remained in `socketIDByEnv` across a short background (<30s)
            // or background network change so silently-dead zombie sockets recycle promptly.
            if resume.wasBackgrounded || resume.hadPendingRoamingRecovery {
                let probeReason = (resume.backgroundDuration.map {
                    $0 < LiveReconnectRoamingState.shortBackgroundProbeThresholdSeconds
                } ?? true) ? "foreground-short" : "foreground"
                self.probeConnectedSocketsOnReconnectQueue(reason: probeReason)
            }
        }
    }

    public func handleNetworkPathSatisfied() {
        handleNetworkPathSatisfied(isExpensive: nil)
    }

    public func handleNetworkPathSatisfied(isExpensive: Bool?) {
        resetPenPathsForRoaming(reason: "network-changed")
        if isEffectivelyBackgrounded() {
            roamingState.markNetworkChangedWhileBackgrounded(isExpensive: isExpensive)
            GoatCoreLog.info("Network path changed while backgrounded; deferring redial until foreground")
            return
        }

        reconnectQueue.async { [weak self] in
            guard let self, !self.isEffectivelyBackgrounded() else { return }
            self.cancelAllPendingDialsForFreshRace(reason: "network-changed")
            if isExpensive == false {
                self.recycleRelaySocketsForDirectRace()
            }
            self.retryOfflineMachinesOnReconnectQueue(reason: "network-changed")
        }
    }

    private func cancelAllPendingDialsForFreshRace(reason: String) {
        let pendingDials: [(envID: String, socketID: String, generation: UInt64)] = lock.withLock {
            var entries: [(String, String, UInt64)] = []
            for envID in machineOrder {
                guard let pendingSock = pendingSocketIDByEnv.removeValue(forKey: envID) else { continue }
                let gen = socketGenerationByEnv[envID] ?? 0
                entries.append((envID, pendingSock, gen))
                if socketIDByEnv[envID] == nil, !revokedEnvIDs.contains(envID) {
                    connectionStatusByEnv[envID] = .offline
                }
            }
            return entries
        }
        for entry in pendingDials {
            GoatCoreLog.info("Canceling pending Pen dial for fresh race reason=\(reason) env=\(entry.envID) socketId=\(entry.socketID) gen=\(entry.generation)")
            socketGovernor.releaseSocket(environmentID: entry.envID, socketID: entry.socketID)
            _ = cancelSupersededPendingDial(
                socketID: entry.socketID,
                generation: entry.generation,
                reason: "superseded-pending"
            )
        }
    }

    private func recycleRelaySocketsForDirectRace() {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        let activeSockets: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }
        var recycledEnvs: [String] = []
        for entry in activeSockets where roaming.isSocketOnRelay(socketID: entry.socketID) {
            if teardownLiveSocketForReconnect(
                environmentID: entry.envID,
                socketID: entry.socketID,
                reason: "roaming-direct-upgrade"
            ) {
                recycledEnvs.append(entry.envID)
            }
        }
        if !recycledEnvs.isEmpty {
            GoatCoreLog.info("Recycled relay sockets for direct race envs=\(recycledEnvs.count)")
            notifyWorkspaceChanged()
        }
    }

    private func probeConnectedSocketsOnReconnectQueue(reason: String) {
        let connectedSockets: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }
        guard !connectedSockets.isEmpty else { return }
        let timeoutSeconds = roamingState.foregroundProbeTimeoutSeconds

        for (envID, socketID) in connectedSockets {
            let subID = roamingState.nextProbeSubID(environmentID: envID)
            let timeoutItem = DispatchWorkItem { [weak self] in
                self?.handleForegroundProbeTimeout(environmentID: envID, socketID: socketID, subID: subID)
            }
            let probe = LiveReconnectRoamingState.ActiveProbe(
                subID: subID,
                socketID: socketID,
                timeoutItem: timeoutItem
            )
            if let previous = roamingState.installProbe(environmentID: envID, probe: probe) {
                cancelProbeEntries([previous])
            }
            LiveSubscriptionHub.shared.register(
                client: self,
                environmentID: envID,
                subID: subID,
                acceptedFrameTypes: [
                    "host_status",
                    "ping",
                    "phone_hello",
                    "cards_changed",
                    "card_changed",
                    "cards_caught_up",
                    "inbox",
                    "fleet",
                    "fleet_delta",
                ]
            ) { [weak self] _, _, _, _ in
                self?.handleForegroundProbeSatisfied(environmentID: envID, socketID: socketID, subID: subID)
            }

            let probeFrame = LiveGoatCoreClientProjections.encodeJSON([
                "type": "subscribe_host_status",
                "subId": subID,
            ])
            do {
                try bridge.sendRawText(socketID: socketID, text: probeFrame)
                reconnectQueue.asyncAfter(deadline: .now() + timeoutSeconds, execute: timeoutItem)
            } catch {
                if let taken = roamingState.takeProbe(environmentID: envID, subID: subID) {
                    cancelProbeEntries([taken])
                } else {
                    timeoutItem.cancel()
                    _ = LiveSubscriptionHub.shared.unregister(subID: subID)
                }
                GoatCoreLog.warning("Foreground probe send failed reason=\(reason) env=\(envID) socketId=\(socketID): \(error)")
                if teardownLiveSocketForReconnect(
                    environmentID: envID,
                    socketID: socketID,
                    reason: "zombie-probe-send-failed"
                ) {
                    notifyWorkspaceChanged()
                    retryOfflineMachinesOnReconnectQueue(reason: "zombie-probe-send-failed")
                }
            }
        }
    }

    private func handleForegroundProbeSatisfied(environmentID: String, socketID: String, subID: String) {
        guard let taken = roamingState.takeProbe(environmentID: environmentID, subID: subID) else {
            return
        }
        taken.timeoutItem.cancel()
        _ = LiveSubscriptionHub.shared.unregister(subID: subID)
        let stillCurrent = lock.withLock { socketIDByEnv[environmentID] == socketID }
        guard stillCurrent else { return }
        let unsubFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "unsubscribe",
            "subId": subID,
        ])
        try? bridge.sendRawText(socketID: socketID, text: unsubFrame)
    }

    private func handleForegroundProbeTimeout(environmentID: String, socketID: String, subID: String) {
        guard let taken = roamingState.takeProbe(environmentID: environmentID, subID: subID) else {
            return
        }
        taken.timeoutItem.cancel()
        _ = LiveSubscriptionHub.shared.unregister(subID: subID)
        guard !isEffectivelyBackgrounded() else { return }
        GoatCoreLog.warning("Foreground zombie socket detected env=\(environmentID) socketId=\(socketID); recycling")
        guard teardownLiveSocketForReconnect(
            environmentID: environmentID,
            socketID: socketID,
            reason: "zombie-probe-timeout"
        ) else {
            return
        }
        notifyWorkspaceChanged()
        retryOfflineMachinesOnReconnectQueue(reason: "zombie-probe-timeout")
    }

    @discardableResult
    private func teardownLiveSocketForReconnect(
        environmentID: String,
        socketID: String,
        reason: String
    ) -> Bool {
        let removed: Bool = lock.withLock {
            guard socketIDByEnv[environmentID] == socketID else { return false }
            socketIDByEnv.removeValue(forKey: environmentID)
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            lastDrainedSocketIDByEnv.removeValue(forKey: environmentID)
            cachedUsageLedgerByEnv.removeValue(forKey: environmentID)
            invalidateOfflineShellSummaryLocked()
            if !revokedEnvIDs.contains(environmentID) {
                connectionStatusByEnv[environmentID] = .offline
            }
            return true
        }
        guard removed else { return false }
        socketGovernor.releaseSocket(environmentID: environmentID, socketID: socketID)
        lock.withLock { _ = pushCoalesceSentSocketIDs.remove(socketID) }
        presenceAndPush.clearSocket(socketID)
        frames.memory.clear(environmentID, socketID: socketID)
        frames.livePreview.handleDisconnected(environmentID: environmentID)
        frames.botSettings.cancelHostStatusWaiters(for: environmentID)
        frames.catalog.clearPoolOwner(for: environmentID)
        frames.rpcSession.onSocketClosed(environmentID: environmentID, socketID: socketID, closeCode: 1006)
        bridge.closeManagedSocket(socketID: socketID, reason: reason)
        failPendingRPCs(for: environmentID, error: GoatCoreError.environmentOffline(environmentID: environmentID))
        return true
    }

    private func cancelProbeEntries(_ probes: [LiveReconnectRoamingState.ActiveProbe]) {
        for probe in probes {
            probe.timeoutItem.cancel()
            _ = LiveSubscriptionHub.shared.unregister(subID: probe.subID)
        }
    }

    func isCurrentSocket(environmentID: String, socketID: String) -> Bool {
        if socketID.isEmpty { return true }
        return lock.withLock {
            socketIDByEnv[environmentID] == socketID || pendingSocketIDByEnv[environmentID] == socketID
        }
    }

    var hasPendingReconnectTimerForTesting: Bool {
        lock.withLock { !reconnectWorkItemByEnv.isEmpty }
    }

    func resetReconnectBackoff(for environmentID: String) {
        lock.withLock {
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
        }
    }

    func scheduleReconnectBackoff(for environmentID: String) {
        if isEffectivelyBackgrounded() {
            lock.withLock {
                reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: environmentID)
            }
            return
        }
        let scheduled: (delay: TimeInterval, attempt: Int, workItem: DispatchWorkItem)? = lock.withLock {
            guard pairedMachines[environmentID] != nil,
                  !revokedEnvIDs.contains(environmentID),
                  socketIDByEnv[environmentID] == nil,
                  pendingSocketIDByEnv[environmentID] == nil else {
                return nil
            }
            let attempt = (reconnectAttemptByEnv[environmentID] ?? 0) + 1
            reconnectAttemptByEnv[environmentID] = attempt
            let exponent = min(max(attempt - 1, 0), 5)
            let rawDelay = reconnectBaseDelaySeconds * pow(2.0, Double(exponent))
            let jitterFactor = Double.random(in: 0.75...1.25)
            let delay = min(reconnectMaxDelaySeconds, max(0.01, rawDelay * jitterFactor))

            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            let token = UUID()
            reconnectTokenByEnv[environmentID] = token
            let item = DispatchWorkItem { [weak self] in
                self?.attemptScheduledReconnect(environmentID: environmentID, token: token)
            }
            reconnectWorkItemByEnv[environmentID] = item
            return (delay, attempt, item)
        }
        guard let scheduled else { return }
        GoatCoreLog.info(
            "Scheduling Pen reconnect env=\(environmentID) attempt=\(scheduled.attempt) delay=\(String(format: "%.2f", scheduled.delay))s"
        )
        reconnectQueue.asyncAfter(deadline: .now() + scheduled.delay, execute: scheduled.workItem)
    }

    private func attemptScheduledReconnect(environmentID: String, token: UUID) {
        if isEffectivelyBackgrounded() {
            lock.withLock {
                if reconnectTokenByEnv[environmentID] == token {
                    reconnectWorkItemByEnv.removeValue(forKey: environmentID)
                    reconnectTokenByEnv.removeValue(forKey: environmentID)
                }
            }
            return
        }
        let record: PersistedPairedMachineRecord? = lock.withLock {
            guard reconnectTokenByEnv[environmentID] == token else { return nil }
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)
            guard !revokedEnvIDs.contains(environmentID),
                  socketIDByEnv[environmentID] == nil,
                  pendingSocketIDByEnv[environmentID] == nil else {
                return nil
            }
            return pairedMachines[environmentID]
        }
        guard let record else { return }
        _ = try? connectMachineSocket(record)
    }

    /// Orders offline machines with `activeMachineID` first, dials the first wave (<=4) immediately
    /// so small fleets and active host reconnect with zero delay, and staggers remaining hosts across
    /// bounded waves (3 per 100ms + 0..30ms jitter) so 21-host wakes never stampede the relay/socket pool.
    func connectMachinesWithStagger(
        _ machines: [PersistedPairedMachineRecord],
        immediateWaveSize: Int = 4,
        ignoreBackgroundGate: Bool = false
    ) {
        guard !machines.isEmpty, (ignoreBackgroundGate || !isEffectivelyBackgrounded()) else { return }
        let activeID = lock.withLock { activeMachineID }
        let ordered: [PersistedPairedMachineRecord] = {
            guard let activeID,
                  let idx = machines.firstIndex(where: { $0.environmentID == activeID }),
                  idx != 0 else {
                return machines
            }
            var copy = machines
            let active = copy.remove(at: idx)
            copy.insert(active, at: 0)
            return copy
        }()

        let immediateCount = min(max(1, immediateWaveSize), ordered.count)
        for idx in 0..<immediateCount {
            _ = try? connectMachineSocket(ordered[idx])
        }
        guard ordered.count > immediateCount else { return }

        let waveSize = 3
        var scheduled: [(delay: TimeInterval, item: DispatchWorkItem)] = []
        scheduled.reserveCapacity(ordered.count - immediateCount)
        lock.withLock {
            for idx in immediateCount..<ordered.count {
                let machine = ordered[idx]
                let envID = machine.environmentID
                guard pairedMachines[envID] != nil,
                      !revokedEnvIDs.contains(envID),
                      socketIDByEnv[envID] == nil,
                      pendingSocketIDByEnv[envID] == nil else {
                    continue
                }
                let waveIndex = (idx - immediateCount) / waveSize
                let baseDelay = min(1.5, Double(waveIndex + 1) * 0.10)
                let jitter = Double.random(in: 0.0...0.03)
                let delay = baseDelay + jitter
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                let token = UUID()
                reconnectTokenByEnv[envID] = token
                let item = DispatchWorkItem { [weak self] in
                    self?.attemptScheduledReconnect(environmentID: envID, token: token)
                }
                reconnectWorkItemByEnv[envID] = item
                scheduled.append((delay, item))
            }
        }
        for entry in scheduled {
            reconnectQueue.asyncAfter(deadline: .now() + entry.delay, execute: entry.item)
        }
    }

    func retryOfflineMachinesImmediately(reason: String) {
        reconnectQueue.async { [weak self] in
            self?.retryOfflineMachinesOnReconnectQueue(reason: reason)
        }
    }

    private func retryOfflineMachinesOnReconnectQueue(reason: String) {
        guard reason == "foreground" || !isEffectivelyBackgrounded() else { return }
        let machines: [PersistedPairedMachineRecord] = lock.withLock {
            var targets: [PersistedPairedMachineRecord] = []
            for envID in machineOrder {
                guard let rec = pairedMachines[envID],
                      !revokedEnvIDs.contains(envID),
                      socketIDByEnv[envID] == nil,
                      pendingSocketIDByEnv[envID] == nil else {
                    continue
                }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID)
                reconnectAttemptByEnv[envID] = 0
                targets.append(rec)
            }
            return targets
        }
        guard !machines.isEmpty else { return }
        GoatCoreLog.info("Immediate Pen reconnect triggered reason=\(reason) machines=\(machines.count)")
        connectMachinesWithStagger(machines, ignoreBackgroundGate: reason == "foreground")
    }

    func startNetworkPathMonitoring() {
        #if canImport(UIKit)
        let observer = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            self?.handleSceneDidEnterBackground()
        }
        if let previous = roamingState.setBackgroundObserver(observer) {
            NotificationCenter.default.removeObserver(previous)
        }
        #endif
        #if canImport(Network)
        let monitor = NWPathMonitor()
        let queue = DispatchQueue(label: "si.goat.native.live-client.network-monitor", qos: .utility)
        final class PathObservationState: @unchecked Sendable {
            private let lock = NSLock()
            private var lastSignature: String?
            func recordAndShouldRetry(status: NWPath.Status, signature: String) -> Bool {
                lock.withLock {
                    let prev = lastSignature
                    lastSignature = signature
                    guard let prev, prev != signature else { return false }
                    return status == .satisfied
                }
            }
        }
        let state = PathObservationState()
        monitor.pathUpdateHandler = { [weak self] path in
            let ifaceNames = path.availableInterfaces.map(\.name).sorted().joined(separator: ",")
            let signature = "\(path.status)|\(path.isExpensive)|\(path.isConstrained)|\(ifaceNames)"
            guard state.recordAndShouldRetry(status: path.status, signature: signature) else { return }
            self?.handleNetworkPathSatisfied(isExpensive: path.isExpensive)
        }
        monitor.start(queue: queue)
        lock.withLock {
            networkMonitorCancel = { monitor.cancel() }
        }
        #endif
    }

    func stopReconnectAndNetworkMonitoring() {
        if let state = LiveReconnectRoamingAssociation.existingState(for: self) {
            if let observer = state.setBackgroundObserver(nil) {
                NotificationCenter.default.removeObserver(observer)
            }
            cancelProbeEntries(state.cancelAllProbes())
        }
        let (items, cancelMonitor) = lock.withLock { () -> ([DispatchWorkItem], (@Sendable () -> Void)?) in
            let pending = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll()
            reconnectTokenByEnv.removeAll()
            let cancel = networkMonitorCancel
            networkMonitorCancel = nil
            return (pending, cancel)
        }
        for item in items {
            item.cancel()
        }
        cancelMonitor?()
    }
}
