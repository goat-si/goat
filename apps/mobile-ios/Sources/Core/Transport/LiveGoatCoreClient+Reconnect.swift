import Foundation
import ObjectiveC
#if canImport(Network)
import Network
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Per-client roaming, background suppression, foreground zombie-probe, `0/N` foreground
/// stalled-reconnect watchdog, and R-17D Hub failover deadline timer state.
///
/// Strict lock order: `LiveGoatCoreClient.lock` -> `LiveReconnectRoamingState.lock` (never reverse).
private final class LiveReconnectRoamingState: @unchecked Sendable {
    static let defaultForegroundProbeTimeoutSeconds: TimeInterval = 3.0
    static let shortBackgroundProbeThresholdSeconds: TimeInterval = 30.0
    static let defaultForegroundWatchdogIntervalSeconds: TimeInterval = LiveFastRecovery.watchdogInterval
    static let defaultPendingDialTimeoutSeconds: TimeInterval = LiveFastRecovery.pendingDialTimeout

    struct ActiveProbe {
        let environmentID: String, subID: String, socketID: String, deadline: DispatchTime, timeoutItem: DispatchWorkItem
        var resetPathOnFailure: Bool
    }

    private let lock = NSLock()
    private var isBackgrounded = false
    private var ignoreStaleHiddenPresence = false
    private var backgroundEnteredAt: Date?
    private var needsRoamingRecoveryOnForeground = false
    private var needsProbeOnForeground = false
    private var needsDirectUpgrade = false
    private var latestPathIsExpensive: Bool?
    /// Changes when the app leaves the screen, so recovery that was queued before can tell.
    private var lifecycleGeneration: UInt64 = 0
    private var probeSequence: UInt64 = 0
    private var probeTimeoutSeconds: TimeInterval = defaultForegroundProbeTimeoutSeconds
    private var activeProbesByEnv: [String: ActiveProbe] = [:]
    private var backgroundObserver: (any NSObjectProtocol)?

    // Seq 920 P0 foreground 0/N watchdog & wedged pending-dial tracking (zero CPU when connected or backgrounded).
    private var watchdogIntervalSeconds: TimeInterval = defaultForegroundWatchdogIntervalSeconds
    private var pendingDialTimeoutSeconds: TimeInterval = defaultPendingDialTimeoutSeconds
    private var pendingDialStartedAtByEnv: [String: (socketID: String, startedAt: Date)] = [:]
    /// Machines whose last dial was cancelled for its age. Pen may need up to 15 s, so their next one gets twice the time.
    private var slowDialEnvs: Set<String> = []
    private var watchdogWorkItem: DispatchWorkItem?
    private var watchdogGeneration: UInt64 = 0

    // R-17D Hub failover grace & failback probe single-shot deadline timer.
    private var failoverTimerWorkItem: DispatchWorkItem?
    private var failoverTimerGeneration: UInt64 = 0

    var foregroundProbeTimeoutSeconds: TimeInterval { lock.withLock { probeTimeoutSeconds } }
    var hasActiveProbes: Bool { lock.withLock { !activeProbesByEnv.isEmpty } }
    func isProbing(environmentID: String, socketID: String) -> Bool { lock.withLock { activeProbesByEnv[environmentID]?.socketID == socketID } }
    var hasActiveWatchdog: Bool { lock.withLock { watchdogWorkItem != nil } }

    func isEffectivelyBackgrounded(presenceVisible: Bool) -> Bool {
        lock.withLock { isEffectivelyBackgroundedLocked(presenceVisible: presenceVisible) }
    }

    private func isEffectivelyBackgroundedLocked(presenceVisible: Bool) -> Bool {
        if isBackgrounded { return true }
        if presenceVisible { ignoreStaleHiddenPresence = false; return false }
        return !ignoreStaleHiddenPresence
    }

    func setForegroundProbeTimeout(_ seconds: TimeInterval) { lock.withLock { probeTimeoutSeconds = max(0.01, seconds) } }
    func setWatchdogIntervals(interval: TimeInterval, pendingDialTimeout: TimeInterval) {
        lock.withLock {
            watchdogIntervalSeconds = max(0.02, interval)
            pendingDialTimeoutSeconds = max(0.02, pendingDialTimeout)
        }
    }

    func recordPendingDial(environmentID: String, socketID: String, now: Date = Date()) {
        lock.withLock { pendingDialStartedAtByEnv[environmentID] = (socketID, now) }
    }

    func clearPendingDial(environmentID: String, unlessSocketID current: String? = nil) {
        lock.withLock {
            if let current, pendingDialStartedAtByEnv[environmentID]?.socketID == current { return }
            pendingDialStartedAtByEnv.removeValue(forKey: environmentID)
        }
    }

    func noteCancelledDial(environmentID: String) { lock.withLock { _ = slowDialEnvs.insert(environmentID) } }
    func forgetCancelledDial(environmentID: String) { lock.withLock { _ = slowDialEnvs.remove(environmentID) } }

    func stalePendingDials(now: Date = Date(), minimumAge: TimeInterval? = nil) -> [(environmentID: String, socketID: String)] {
        lock.withLock {
            return pendingDialStartedAtByEnv.compactMap { envID, entry in
                let cutoff = minimumAge ?? pendingDialTimeoutSeconds * (slowDialEnvs.contains(envID) ? 2 : 1)
                return now.timeIntervalSince(entry.startedAt) >= cutoff ? (envID, entry.socketID) : nil
            }
        }
    }

    /// Atomically checks `!isBackgrounded` under `roamingState.lock` before arming so concurrent
    /// `markEnteredBackground` can never leave a live watchdog timer armed while backgrounded.
    func armWatchdogIfNeeded(
        presenceVisible: Bool,
        schedule: (_ generation: UInt64, _ delay: TimeInterval) -> DispatchWorkItem
    ) -> DispatchWorkItem? {
        lock.withLock {
            if isEffectivelyBackgroundedLocked(presenceVisible: presenceVisible) {
                let prev = watchdogWorkItem; watchdogWorkItem = nil; watchdogGeneration &+= 1
                return prev
            }
            guard watchdogWorkItem == nil else { return nil }
            watchdogGeneration &+= 1
            watchdogWorkItem = schedule(watchdogGeneration, watchdogIntervalSeconds)
            return nil
        }
    }

    func disarmWatchdog() -> DispatchWorkItem? {
        lock.withLock {
            let prev = watchdogWorkItem; watchdogWorkItem = nil; watchdogGeneration &+= 1; return prev
        }
    }

    func consumeWatchdogTick(generation: UInt64) -> Bool {
        lock.withLock {
            guard watchdogGeneration == generation, watchdogWorkItem != nil else { return false }
            watchdogWorkItem = nil; return true
        }
    }

    func scheduleFailoverDeadline(
        presenceVisible: Bool,
        delay: TimeInterval,
        schedule: (_ generation: UInt64, _ delay: TimeInterval) -> DispatchWorkItem
    ) -> DispatchWorkItem? {
        lock.withLock {
            let prev = failoverTimerWorkItem
            failoverTimerGeneration &+= 1
            if isEffectivelyBackgroundedLocked(presenceVisible: presenceVisible) {
                failoverTimerWorkItem = nil; return prev
            }
            failoverTimerWorkItem = schedule(failoverTimerGeneration, delay)
            return prev
        }
    }

    func disarmFailoverTimer() -> DispatchWorkItem? {
        lock.withLock {
            let prev = failoverTimerWorkItem; failoverTimerWorkItem = nil; failoverTimerGeneration &+= 1; return prev
        }
    }

    func consumeFailoverTick(generation: UInt64) -> Bool {
        lock.withLock {
            guard failoverTimerGeneration == generation, failoverTimerWorkItem != nil else { return false }
            failoverTimerWorkItem = nil; return true
        }
    }

    func markEnteredBackground(now: Date) -> (probes: [ActiveProbe], watchdog: DispatchWorkItem?, failover: DispatchWorkItem?) {
        lock.withLock {
            isBackgrounded = true; ignoreStaleHiddenPresence = false; lifecycleGeneration &+= 1
            slowDialEnvs = []
            if backgroundEnteredAt == nil { backgroundEnteredAt = now }
            let probes = Array(activeProbesByEnv.values); activeProbesByEnv.removeAll()
            let wd = watchdogWorkItem; watchdogWorkItem = nil; watchdogGeneration &+= 1
            let ft = failoverTimerWorkItem; failoverTimerWorkItem = nil; failoverTimerGeneration &+= 1
            return (probes, wd, ft)
        }
    }

    func noteNetworkPath(isExpensive: Bool?, isDeferred: Bool) {
        lock.withLock {
            latestPathIsExpensive = isExpensive
            if isExpensive == false { needsDirectUpgrade = true }
            if isDeferred { needsRoamingRecoveryOnForeground = true }
        }
    }

    /// True once for a move to an inexpensive path, and only while the phone is still on one.
    func takeDirectUpgrade(generation: UInt64? = nil) -> Bool {
        lock.withLock {
            guard generation == nil || generation == lifecycleGeneration else { return false }
            defer { needsDirectUpgrade = false }
            return needsDirectUpgrade && latestPathIsExpensive == false
        }
    }

    func markBecameActive(presenceWasHidden: Bool) -> UInt64 {
        lock.withLock {
            if isBackgrounded || (presenceWasHidden && !ignoreStaleHiddenPresence) { needsProbeOnForeground = true }
            isBackgrounded = false; ignoreStaleHiddenPresence = presenceWasHidden
            return lifecycleGeneration
        }
    }

    func isCurrent(generation: UInt64) -> Bool { lock.withLock { lifecycleGeneration == generation } }

    /// What this return to the screen owes. Nil when the app left again, and then the next return owes it.
    func takeResume(generation: UInt64, activatedAt: Date) -> (needsProbe: Bool, backgroundDuration: TimeInterval?)? {
        lock.withLock {
            guard lifecycleGeneration == generation else { return nil }
            defer { backgroundEnteredAt = nil; needsRoamingRecoveryOnForeground = false; needsProbeOnForeground = false }
            return (needsProbeOnForeground || needsRoamingRecoveryOnForeground, backgroundEnteredAt.map { max(0, activatedAt.timeIntervalSince($0)) })
        }
    }

    func nextProbeSubID(environmentID: String) -> String { lock.withLock { probeSequence &+= 1; return "probe-fg-\(environmentID)-\(probeSequence)" } }
    func installProbe(environmentID: String, probe: ActiveProbe) -> Bool {
        lock.withLock {
            guard !isBackgrounded else { return false }
            if activeProbesByEnv[environmentID]?.socketID == probe.socketID {
                if probe.resetPathOnFailure { activeProbesByEnv[environmentID]?.resetPathOnFailure = true }
                return false
            }
            activeProbesByEnv.updateValue(probe, forKey: environmentID)?.timeoutItem.cancel()
            return true
        }
    }
    func takeProbe(environmentID: String, socketID: String, subID: String?, reply: Bool = false) -> ActiveProbe? {
        lock.withLock {
            guard let cur = activeProbesByEnv[environmentID], cur.socketID == socketID,
                  subID == nil || subID == cur.subID, !reply || DispatchTime.now() < cur.deadline else { return nil }
            return activeProbesByEnv.removeValue(forKey: environmentID)
        }
    }
    func cancelAllProbes() -> [ActiveProbe] { lock.withLock { let all = Array(activeProbesByEnv.values); activeProbesByEnv.removeAll(); return all } }
    func setBackgroundObserver(_ observer: (any NSObjectProtocol)?) -> (any NSObjectProtocol)? {
        lock.withLock { let prev = backgroundObserver; backgroundObserver = observer; return prev }
    }
}

private enum LiveReconnectRoamingAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
    /// Must be called ONLY while holding `client.lock`.
    static func existingStateLocked(for client: LiveGoatCoreClient) -> LiveReconnectRoamingState? {
        objc_getAssociatedObject(client, &key) as? LiveReconnectRoamingState
    }
    static func existingState(for client: LiveGoatCoreClient) -> LiveReconnectRoamingState? {
        client.lock.withLock { existingStateLocked(for: client) }
    }
    static func state(for client: LiveGoatCoreClient) -> LiveReconnectRoamingState {
        client.lock.withLock {
            if let existing = existingStateLocked(for: client) { return existing }
            let created = LiveReconnectRoamingState()
            objc_setAssociatedObject(client, &key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }
}

extension LiveGoatCoreClient: LiveReconnectLifecycleClient {
    static let manualRefreshReason = "manual-refresh"
    private var roamingState: LiveReconnectRoamingState { LiveReconnectRoamingAssociation.state(for: self) }
    var hasLivenessProbeInFlight: Bool { roamingState.hasActiveProbes }
    func isProbing(environmentID: String, socketID: String) -> Bool { roamingState.isProbing(environmentID: environmentID, socketID: socketID) }
    func isEffectivelyBackgrounded() -> Bool { roamingState.isEffectivelyBackgrounded(presenceVisible: presenceAndPush.currentPresence().visible) }

    func setForegroundProbeTimeoutForTesting(_ seconds: TimeInterval) { roamingState.setForegroundProbeTimeout(seconds) }
    func setForegroundWatchdogIntervalsForTesting(interval: TimeInterval, pendingDialTimeout: TimeInterval) {
        roamingState.setWatchdogIntervals(interval: interval, pendingDialTimeout: pendingDialTimeout)
    }
    var hasActiveForegroundProbeForTesting: Bool { roamingState.hasActiveProbes }
    var hasActiveForegroundWatchdogForTesting: Bool { roamingState.hasActiveWatchdog }
    var hasPendingReconnectTimerForTesting: Bool { lock.withLock { !reconnectWorkItemByEnv.isEmpty } }
    func runForegroundReconnectWatchdogTickForTesting(now: Date = Date()) {
        var capturedGen: UInt64?
        _ = roamingState.disarmWatchdog()
        _ = roamingState.armWatchdogIfNeeded(presenceVisible: true) { gen, _ in capturedGen = gen; return DispatchWorkItem {} }
        if let gen = capturedGen { runForegroundReconnectWatchdogTick(generation: gen, now: now) }
    }

    func recordPendingDialTimestamp(environmentID: String, socketID: String) {
        roamingState.recordPendingDial(environmentID: environmentID, socketID: socketID)
        prepareRecoveryForDial(environmentID: environmentID)
    }

    func clearPendingDialTimestamp(environmentID: String) {
        // The close of an older socket must not hide how long the current dial has been waiting.
        let (pending, isUp) = lock.withLock { (pendingSocketIDByEnv[environmentID], socketIDByEnv[environmentID] != nil) }
        roamingState.clearPendingDial(environmentID: environmentID, unlessSocketID: pending)
        if isUp { roamingState.forgetCancelledDial(environmentID: environmentID) }
        signalRecoveryProgress()
    }

    /// Must be called ONLY while holding `client.lock` (strict `client.lock` -> `roamingState.lock` order).
    /// Returns any cancelled work item so the caller cancels it outside locks.
    func disarmForegroundReconnectWatchdogLocked() -> DispatchWorkItem? {
        LiveReconnectRoamingAssociation.existingStateLocked(for: self)?.disarmWatchdog()
    }

    func disarmForegroundReconnectWatchdog() {
        let cancelled = lock.withLock { disarmForegroundReconnectWatchdogLocked() }
        cancelled?.cancel()
    }

    /// Atomically checks `socketIDByEnv.isEmpty`, enabled non-revoked machines, and foreground state
    /// under `client.lock` -> `roamingState.lock` so concurrent `promoteConnectedSocket` or
    /// `handleSceneDidEnterBackground` can NEVER leave a live watchdog armed while connected/backgrounded.
    func armForegroundReconnectWatchdogIfNeeded() {
        defer { signalRecoveryProgress() }
        let overrides = machineStore.currentOverrides()
        let presenceVisible = presenceAndPush.currentPresence().visible
        let state = roamingState
        let cancelled: DispatchWorkItem? = lock.withLock {
            let hasEligible = socketIDByEnv.isEmpty && machineOrder.contains {
                pairedMachines[$0] != nil && !revokedEnvIDs.contains($0) && !overrides.isDisabled($0)
            }
            guard hasEligible else { return state.disarmWatchdog() }
            return state.armWatchdogIfNeeded(presenceVisible: presenceVisible) { [weak self] gen, delay in
                let item = DispatchWorkItem { [weak self] in self?.runForegroundReconnectWatchdogTick(generation: gen) }
                self?.reconnectQueue.asyncAfter(deadline: .now() + delay, execute: item)
                return item
            }
        }
        cancelled?.cancel()
    }

    /// Schedules a single-shot timer from R-17D `hubFailoverNextDeadlineMs` (0% CPU when `nil` or backgrounded)
    /// to pump failover grace (10s), failback stability (15s), and preferred-hub failback probes (60s).
    func scheduleFailoverDeadlineTimerIfNeeded() {
        guard socketGovernor.hasSupervisorBridge else { return }
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        let presenceVisible = presenceAndPush.currentPresence().visible
        let state = roamingState
        let nextDeadlineMs = socketGovernor.hubFailoverNextDeadlineMs(nowMs: nowMs)
        let cancelled: DispatchWorkItem? = lock.withLock {
            guard let deadlineMs = nextDeadlineMs else { return state.disarmFailoverTimer() }
            let deltaSeconds = max(0.02, Double(deadlineMs > nowMs ? (deadlineMs - nowMs) : 0) / 1000.0)
            return state.scheduleFailoverDeadline(presenceVisible: presenceVisible, delay: deltaSeconds) { [weak self] gen, delay in
                let item = DispatchWorkItem { [weak self] in self?.runFailoverDeadlineTick(generation: gen) }
                self?.reconnectQueue.asyncAfter(deadline: .now() + delay, execute: item)
                return item
            }
        }
        cancelled?.cancel()
    }

    private func runFailoverDeadlineTick(generation: UInt64) {
        guard roamingState.consumeFailoverTick(generation: generation), !isEffectivelyBackgrounded() else { return }
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        bridge.syncSupervisorTick(nowMs: nowMs)
        let state = socketGovernor.hubFailoverState()
        _ = promoteFailoverActiveHubIfNeeded(state, dialIfDisconnected: true)
        // Dial failback probe on Socket #2 when SupervisorHandle schedules one and slot #2 is free.
        if let probeID = state.failbackProbeID, !machineStore.currentOverrides().isDisabled(probeID) {
            let probeRecord: PersistedPairedMachineRecord? = lock.withLock {
                guard let rec = pairedMachines[probeID], !revokedEnvIDs.contains(probeID),
                      socketIDByEnv[probeID] == nil, pendingSocketIDByEnv[probeID] == nil else { return nil }
                return rec
            }
            if let probeRecord, socketGovernor.currentDirectEnvironmentID == nil {
                _ = try? connectMachineSocket(probeRecord, demand: .explicitDirect)
            }
        }
        scheduleFailoverDeadlineTimerIfNeeded()
    }

    /// Cancels every dial wedged past `pendingDialTimeout` (half-open QUIC dial after host restart).
    func evictStalledPendingDials(nowMs: UInt64, now: Date = Date()) -> [(environmentID: String, wasGoverned: Bool)] {
        var evicted: [(environmentID: String, wasGoverned: Bool)] = []
        for entry in roamingState.stalePendingDials(now: now) {
            let gen: UInt64? = lock.withLock {
                guard pendingSocketIDByEnv[entry.environmentID] == entry.socketID else { return nil }
                pendingSocketIDByEnv.removeValue(forKey: entry.environmentID)
                if socketIDByEnv[entry.environmentID] == nil, !revokedEnvIDs.contains(entry.environmentID) {
                    connectionStatusByEnv[entry.environmentID] = .offline
                }
                return socketGenerationByEnv[entry.environmentID] ?? 0
            }
            guard let gen else { continue }
            evicted.append((entry.environmentID, socketGovernor.shouldAutoReconnect(environmentID: entry.environmentID)))
            roamingState.clearPendingDial(environmentID: entry.environmentID)
            roamingState.noteCancelledDial(environmentID: entry.environmentID)
            socketGovernor.releaseSocket(environmentID: entry.environmentID, socketID: entry.socketID)
            _ = cancelSupersededPendingDial(socketID: entry.socketID, generation: gen, reason: "superseded-pending")
            let failover = socketGovernor.reportHubHealth(environmentID: entry.environmentID, health: .down, nowMs: nowMs)
            applyGovernorEvictions(failover.evicted)
            GoatCoreLog.warning("Foreground watchdog cancelled stalled pending dial env=\(entry.environmentID) socketId=\(entry.socketID)")
        }
        return evicted
    }

    func runForegroundReconnectWatchdogTick(generation: UInt64, now: Date = Date()) {
        guard roamingState.consumeWatchdogTick(generation: generation), !isEffectivelyBackgrounded() else { return }
        let nowMs = UInt64(max(0, now.timeIntervalSince1970 * 1000.0))
        guard lock.withLock({ socketIDByEnv.isEmpty }) else { return }

        // 1. Evict wedged pending dials and schedule backoff immediately so hung hosts do not
        //    look stranded and trigger an immediate backoff-resetting redial storm.
        let evicted = evictStalledPendingDials(nowMs: nowMs, now: now)
        if !evicted.isEmpty {
            if lock.withLock({ socketIDByEnv.isEmpty }) {
                resetPenPathsForRoaming(reason: "foreground-watchdog-stalled")
            }
            for entry in evicted where entry.wasGoverned {
                scheduleReconnectBackoff(for: entry.environmentID)
            }
        }

        // 2. Pump R-17D supervisor tick & promote standby Hub if grace elapsed.
        bridge.syncSupervisorTick(nowMs: nowMs)
        let promotedStandby = socketGovernor.hasSupervisorBridge
            && promoteFailoverActiveHubIfNeeded(socketGovernor.hubFailoverState(), dialIfDisconnected: false)

        // 3. Only reset backoff when genuinely stranded (no live socket, no pending dial, AND no
        //    healthy backoff timer, and not just evicted) or when promoting a standby Hub.
        let strandedOffline = evicted.isEmpty && lock.withLock {
            socketIDByEnv.isEmpty && pendingSocketIDByEnv.isEmpty && reconnectWorkItemByEnv.isEmpty
        }
        if strandedOffline || promotedStandby {
            resetPenPathsForRoaming(reason: "foreground-watchdog")
            let targets = governedHomeMachineForAutoConnect()
            for target in targets {
                resetReconnectBackoff(for: target.environmentID)
                _ = try? connectMachineSocket(target, demand: .homeOrExisting)
            }
        }
        scheduleFailoverDeadlineTimerIfNeeded()
        armForegroundReconnectWatchdogIfNeeded()
    }

    func resetPenPathsForRoaming(reason: String) {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        roaming.penForgetPaths()
        let retired = roaming.penRetireTunnels()
        roaming.noteDirectHintNetworkChanged()
        GoatCoreLog.info("Pen roaming path reset reason=\(reason) retiredTunnelSets=\(retired)")
    }

    @discardableResult
    func cancelSupersededPendingDial(socketID: String, generation: UInt64, reason: String = "superseded-pending") -> Bool {
        if let roaming = bridge as? any PenRoamingBridgeProtocol {
            return roaming.cancelPendingSocketOpen(socketID: socketID, generation: generation)
        }
        bridge.closeManagedSocket(socketID: socketID, reason: reason)
        return true
    }

    public func handleSceneDidEnterBackground() { handleSceneDidEnterBackground(at: Date()) }

    func handleSceneDidEnterBackground(at now: Date) {
        LiveLoopbackAssetServer.shared.suspend()
        let nowMs = UInt64(max(0, now.timeIntervalSince1970 * 1000.0))
        let state = roamingState
        let (cancelled, pendingTimers) = lock.withLock { () -> ((probes: [LiveReconnectRoamingState.ActiveProbe], watchdog: DispatchWorkItem?, failover: DispatchWorkItem?), [DispatchWorkItem]) in
            let res = state.markEnteredBackground(now: now)
            let items = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll(); reconnectTokenByEnv.removeAll()
            return (res, items)
        }
        cancelled.watchdog?.cancel()
        cancelled.failover?.cancel()
        connectionRecovery.disarmHeartbeat()
        connectionRecovery.forgetProbeClosures()
        cancelled.probes.forEach { $0.timeoutItem.cancel() }
        let abandoned = cancelled.probes.map { ($0.environmentID, $0.socketID, $0.subID) }
        if !abandoned.isEmpty {
            reconnectQueue.async { [weak self] in
                for (envID, socketID, subID) in abandoned { self?.endStatusProbe(environmentID: envID, socketID: socketID, subID: subID) }
            }
        }
        pendingTimers.forEach { $0.cancel() }
        if let sup = bridge as? any NativeSupervisorBridgeProtocol {
            sup.syncSupervisorLifecyclePhase(.background, nowMs: nowMs)
            sup.syncSupervisorBackgroundQuiesce(nowMs: nowMs)
            for watched in socketGovernor.hubFailoverWatchedIDs() {
                _ = socketGovernor.reportHubHealth(environmentID: watched, health: .paused, nowMs: nowMs)
            }
        }
        GoatCoreLog.info("Entered background; suppressed pending reconnect timers count=\(pendingTimers.count)")
    }

    public func handleSceneDidBecomeActive() {
        LiveLoopbackAssetServer.shared.resume()
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        let state = roamingState, activatedAt = Date()
        let generation = state.markBecameActive(presenceWasHidden: !presenceAndPush.currentPresence().visible)
        if let sup = bridge as? any NativeSupervisorBridgeProtocol {
            sup.syncSupervisorLifecyclePhase(.active, nowMs: nowMs)
            _ = socketGovernor.resetHubFailoverFailures(nowMs: nowMs)
        }
        resetPenPathsForRoaming(reason: "foreground")
        reconnectQueue.async { [weak self] in
            guard let self, state.isCurrent(generation: generation) else { return }
            self.cancelAllPendingDialsForFreshRace(reason: "foreground-roam")
            self.releasePassingRefusals()
            if state.takeDirectUpgrade(generation: generation) { self.recycleRelaySocketsForDirectRace() }
            guard state.isCurrent(generation: generation) else { return }
            self.retryOfflineMachinesOnReconnectQueue(reason: "foreground")
            guard let resume = state.takeResume(generation: generation, activatedAt: activatedAt) else { return }
            if resume.needsProbe {
                let reason = (resume.backgroundDuration.map { $0 < LiveReconnectRoamingState.shortBackgroundProbeThresholdSeconds } ?? false)
                    ? "foreground-short" : "foreground"
                self.probeConnectedSocketsOnReconnectQueue(reason: reason)
            }
            self.scheduleFailoverDeadlineTimerIfNeeded()
            self.armForegroundReconnectWatchdogIfNeeded()
            self.armConnectionHeartbeatIfNeeded()
        }
    }

    public func handleNetworkPathSatisfied() { handleNetworkPathSatisfied(isExpensive: nil) }

    public func handleNetworkPathSatisfied(isExpensive: Bool?) {
        let nowMs = UInt64(max(0, Date().timeIntervalSince1970 * 1000.0))
        if let sup = bridge as? any NativeSupervisorBridgeProtocol {
            sup.syncSupervisorNetworkPathChanged(nowMs: nowMs)
            _ = socketGovernor.resetHubFailoverFailures(nowMs: nowMs)
        }
        resetPenPathsForRoaming(reason: "network-changed")
        (bridge as? any PenRoamingBridgeProtocol)?.evictIdleHttpSessions()
        let state = roamingState, isAway = isEffectivelyBackgrounded()
        state.noteNetworkPath(isExpensive: isExpensive, isDeferred: isAway)
        if isAway {
            GoatCoreLog.info("Network path changed while backgrounded; deferring redial until foreground")
            return
        }
        reconnectQueue.async { [weak self] in
            guard let self, !self.isEffectivelyBackgrounded() else { return }
            self.cancelAllPendingDialsForFreshRace(reason: "network-changed")
            if state.takeDirectUpgrade() { self.recycleRelaySocketsForDirectRace() }
            self.retryOfflineMachinesOnReconnectQueue(reason: "network-changed")
            self.probeConnectedSocketsOnReconnectQueue(reason: "network-changed")
            self.scheduleFailoverDeadlineTimerIfNeeded()
            self.armForegroundReconnectWatchdogIfNeeded()
        }
    }

    func cancelAllPendingDialsForFreshRace(reason: String, minimumAge: TimeInterval = 0) {
        let oldEnough: Set<String>? = minimumAge > 0 ? Set(roamingState.stalePendingDials(minimumAge: minimumAge).map(\.environmentID)) : nil
        let pendingDials: [(envID: String, socketID: String, generation: UInt64)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard oldEnough?.contains(envID) ?? true, let pendingSock = pendingSocketIDByEnv.removeValue(forKey: envID) else { return nil }
                if socketIDByEnv[envID] == nil, !revokedEnvIDs.contains(envID) { connectionStatusByEnv[envID] = .offline }
                return (envID, pendingSock, socketGenerationByEnv[envID] ?? 0)
            }
        }
        for e in pendingDials {
            roamingState.clearPendingDial(environmentID: e.envID)
            socketGovernor.releaseSocket(environmentID: e.envID, socketID: e.socketID)
            _ = cancelSupersededPendingDial(socketID: e.socketID, generation: e.generation, reason: "superseded-pending")
        }
    }

    private func recycleRelaySocketsForDirectRace() {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        let active: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }
        var recycled = 0
        for e in active where roaming.isSocketOnRelay(socketID: e.socketID) {
            if teardownLiveSocketForReconnect(environmentID: e.envID, socketID: e.socketID, reason: "roaming-direct-upgrade") { recycled += 1 }
        }
        if recycled > 0 { notifyWorkspaceChanged() }
    }

    func probeConnectedSocketsOnReconnectQueue(
        reason: String, timeout explicitTimeout: TimeInterval? = nil, skipping: (_ environmentID: String, _ socketID: String) -> Bool = { _, _ in false }
    ) {
        let connected: [(envID: String, socketID: String)] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let sock = socketIDByEnv[envID], !revokedEnvIDs.contains(envID) else { return nil }
                return (envID, sock)
            }
        }.filter { !skipping($0.envID, $0.socketID) }
        guard !connected.isEmpty else { return }
        let baseTimeout = explicitTimeout ?? roamingState.foregroundProbeTimeoutSeconds
        for (envID, socketID) in connected {
            let timeout = connectionRecovery.probeTimeout(baseTimeout, environmentID: envID)
            let subID = roamingState.nextProbeSubID(environmentID: envID)
            let timeoutItem = DispatchWorkItem { [weak self] in self?.handleForegroundProbeTimeout(environmentID: envID, socketID: socketID, subID: subID) }
            let probe = LiveReconnectRoamingState.ActiveProbe(
                environmentID: envID, subID: subID, socketID: socketID, deadline: .now() + timeout, timeoutItem: timeoutItem,
                resetPathOnFailure: reason == "foreground" || reason == Self.manualRefreshReason
            )
            guard roamingState.installProbe(environmentID: envID, probe: probe) else { continue }
            reconnectQueue.asyncAfter(deadline: probe.deadline, execute: timeoutItem)
            do {
                try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "subscribe_host_status", "subId": subID]))
            } catch {
                handleForegroundProbeTimeout(environmentID: envID, socketID: socketID, subID: subID, sendFailed: true)
            }
        }
    }

    /// The host keeps sending a status subscription until it is told to stop. A closed socket took its own along.
    func endStatusProbe(environmentID: String, socketID: String, subID: String) {
        guard lock.withLock({ socketIDByEnv[environmentID] == socketID }) else { return }
        try? bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": subID]))
    }

    func handleProbeHostStatus(environmentID: String, socketID: String, subID: String?) {
        if let subID { connectionRecovery.endActionProbe(subID: subID, socketID: socketID, answered: true) }
        guard let probe = roamingState.takeProbe(environmentID: environmentID, socketID: socketID, subID: subID, reply: true) else { return }
        probe.timeoutItem.cancel()
        signalRecoveryProgress()
        endStatusProbe(environmentID: environmentID, socketID: socketID, subID: probe.subID)
    }

    func handleForegroundProbeTimeout(environmentID: String, socketID: String, subID: String, sendFailed: Bool = false) {
        guard let probe = roamingState.takeProbe(environmentID: environmentID, socketID: socketID, subID: subID) else { return }
        defer { signalRecoveryProgress() }
        probe.timeoutItem.cancel()
        let reason = sendFailed ? "zombie-probe-send-failed" : "zombie-probe-timeout"
        guard !isEffectivelyBackgrounded() else { return endStatusProbe(environmentID: environmentID, socketID: socketID, subID: probe.subID) }
        guard teardownLiveSocketForReconnect(environmentID: environmentID, socketID: socketID, reason: reason) else { return }
        if probe.resetPathOnFailure {
            (bridge as? any NativeNetworkPathBridge)?.syncSupervisorNetworkPathChanged(nowMs: UInt64(max(0, Date().timeIntervalSince1970 * 1000)))
        }
        if !sendFailed { connectionRecovery.noteProbeClosure(environmentID: environmentID) }
        redialAfterDeadSocket(reason: reason)
    }

    @discardableResult
    func teardownLiveSocketForReconnect(environmentID: String, socketID: String, reason: String) -> Bool {
        let removed: Bool = lock.withLock {
            guard socketIDByEnv[environmentID] == socketID else { return false }
            socketIDByEnv.removeValue(forKey: environmentID)
            subscribedThreadsByEnv.removeValue(forKey: environmentID)
            lastDrainedSocketIDByEnv.removeValue(forKey: environmentID)
            invalidateOfflineShellSummaryLocked()
            if !revokedEnvIDs.contains(environmentID) { connectionStatusByEnv[environmentID] = .offline }
            return true
        }
        guard removed else { return false }
        socketGovernor.releaseSocket(environmentID: environmentID, socketID: socketID)
        bridge.closeManagedSocket(socketID: socketID, reason: reason)
        performSocketClosedTeardown(environmentID: environmentID, socketID: socketID, wasActive: true, closeCode: 1006, isRevoked: false)
        return true
    }

    func isCurrentSocket(environmentID: String, socketID: String) -> Bool {
        socketID.isEmpty || lock.withLock { socketIDByEnv[environmentID] == socketID || pendingSocketIDByEnv[environmentID] == socketID }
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
        defer { signalRecoveryProgress() }
        if isEffectivelyBackgrounded() {
            lock.withLock { reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel(); reconnectTokenByEnv.removeValue(forKey: environmentID) }
            return
        }
        let maxDelay = reconnectDelayCap(environmentID: environmentID)
        let floor = connectionRecovery.dataCapRemaining(environmentID: environmentID) ?? 0
        let scheduled: (delay: TimeInterval, attempt: Int, workItem: DispatchWorkItem)? = lock.withLock {
            guard pairedMachines[environmentID] != nil, !revokedEnvIDs.contains(environmentID),
                  socketIDByEnv[environmentID] == nil, pendingSocketIDByEnv[environmentID] == nil else { return nil }
            let attempt = (reconnectAttemptByEnv[environmentID] ?? 0) + 1
            reconnectAttemptByEnv[environmentID] = attempt
            let raw = reconnectBaseDelaySeconds * pow(2.0, Double(min(max(attempt - 1, 0), 5)))
            let delay = max(floor, min(maxDelay, max(0.01, raw * Double.random(in: 0.75...1.25))))
            return (delay, attempt, replaceReconnectTimerLocked(environmentID: environmentID, attempt: attempt))
        }
        guard let scheduled else { return }
        reconnectQueue.asyncAfter(deadline: .now() + scheduled.delay, execute: scheduled.workItem)
    }

    /// Must be called while holding the client lock. The caller schedules the returned item.
    func replaceReconnectTimerLocked(environmentID: String, attempt: Int) -> DispatchWorkItem {
        reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
        let token = UUID(); reconnectTokenByEnv[environmentID] = token
        let item = DispatchWorkItem { [weak self] in self?.attemptScheduledReconnect(environmentID: environmentID, token: token, attempt: attempt) }
        reconnectWorkItemByEnv[environmentID] = item
        return item
    }

    private func attemptScheduledReconnect(environmentID: String, token: UUID, attempt: Int) {
        if isEffectivelyBackgrounded() {
            lock.withLock {
                if reconnectTokenByEnv[environmentID] == token {
                    reconnectWorkItemByEnv.removeValue(forKey: environmentID); reconnectTokenByEnv.removeValue(forKey: environmentID)
                }
            }
            return
        }
        let (record, allSocketsDown): (PersistedPairedMachineRecord?, Bool) = lock.withLock {
            guard reconnectTokenByEnv[environmentID] == token else { return (nil, false) }
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)
            guard !revokedEnvIDs.contains(environmentID), socketIDByEnv[environmentID] == nil, pendingSocketIDByEnv[environmentID] == nil else {
                return (nil, false)
            }
            return (pairedMachines[environmentID], socketIDByEnv.isEmpty)
        }
        guard let record else { return }
        if allSocketsDown { resetPenPathsForRoaming(reason: "reconnect-backoff") }
        // Another machine that took the direct slot meanwhile keeps it.
        let isWanted = connectionRecovery.takeRefusedExplicitDial(environmentID: environmentID) && socketGovernor.currentDirectEnvironmentID == nil
        _ = try? connectMachineSocket(record, demand: isWanted ? .explicitDirect : .homeOrExisting)
    }

    func connectMachinesWithStagger(_ machines: [PersistedPairedMachineRecord], immediateWaveSize: Int = 4, ignoreBackgroundGate: Bool = false) {
        guard !machines.isEmpty, (ignoreBackgroundGate || !isEffectivelyBackgrounded()) else { return }
        let activeID = lock.withLock { activeMachineID }
        var ordered = machines
        if let activeID, let idx = ordered.firstIndex(where: { $0.environmentID == activeID }), idx != 0 {
            ordered.insert(ordered.remove(at: idx), at: 0)
        }
        let immediate = min(max(1, immediateWaveSize), ordered.count)
        for idx in 0..<immediate { _ = try? connectMachineSocket(ordered[idx]) }
        guard ordered.count > immediate else { return }
        var scheduled: [(TimeInterval, DispatchWorkItem)] = []
        lock.withLock {
            for idx in immediate..<ordered.count {
                let envID = ordered[idx].environmentID
                guard pairedMachines[envID] != nil, !revokedEnvIDs.contains(envID),
                      socketIDByEnv[envID] == nil, pendingSocketIDByEnv[envID] == nil else { continue }
                let delay = min(1.5, Double((idx - immediate) / 3 + 1) * 0.10) + Double.random(in: 0.0...0.03)
                scheduled.append((delay, replaceReconnectTimerLocked(environmentID: envID, attempt: 1)))
            }
        }
        for (delay, item) in scheduled { reconnectQueue.asyncAfter(deadline: .now() + delay, execute: item) }
    }

    func retryOfflineMachinesImmediately(reason: String) {
        reconnectQueue.async { [weak self] in self?.retryOfflineMachinesOnReconnectQueue(reason: reason) }
    }

    func retryOfflineMachinesOnReconnectQueue(reason: String) {
        let askedByPerson = reason == "foreground" || reason == Self.manualRefreshReason
        guard askedByPerson || !isEffectivelyBackgrounded() else { return }
        let machines: [PersistedPairedMachineRecord] = lock.withLock {
            machineOrder.compactMap { envID in
                guard let rec = pairedMachines[envID], !revokedEnvIDs.contains(envID),
                      socketIDByEnv[envID] == nil, pendingSocketIDByEnv[envID] == nil else { return nil }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID)
                reconnectAttemptByEnv[envID] = 0
                return rec
            }
        }
        guard !machines.isEmpty else { return }
        connectMachinesWithStagger(machines, ignoreBackgroundGate: askedByPerson)
    }

    func startNetworkPathMonitoring() {
        #if canImport(UIKit)
        let observer = NotificationCenter.default.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: nil) { [weak self] _ in
            self?.handleSceneDidEnterBackground()
        }
        if let prev = roamingState.setBackgroundObserver(observer) { NotificationCenter.default.removeObserver(prev) }
        #endif
        #if canImport(Network)
        let monitor = NWPathMonitor()
        final class PathObservationState: @unchecked Sendable {
            private let lock = NSLock(); private var last: String?
            func recordAndShouldRetry(status: NWPath.Status, sig: String) -> Bool {
                lock.withLock { let prev = last; last = sig; return prev != nil && prev != sig && status == .satisfied }
            }
        }
        let state = PathObservationState()
        monitor.pathUpdateHandler = { [weak self] path in
            let sig = "\(path.status)|\(path.isExpensive)|\(path.isConstrained)|\(path.availableInterfaces.map(\.name).sorted().joined(separator: ","))"
            if state.recordAndShouldRetry(status: path.status, sig: sig) { self?.handleNetworkPathSatisfied(isExpensive: path.isExpensive) }
        }
        monitor.start(queue: DispatchQueue(label: "si.goat.native.live-client.network-monitor", qos: .utility))
        lock.withLock { networkMonitorCancel = { monitor.cancel() } }
        #endif
    }

    func stopReconnectAndNetworkMonitoring() {
        stopConnectionRecovery()
        if let state = LiveReconnectRoamingAssociation.existingState(for: self) {
            if let obs = state.setBackgroundObserver(nil) { NotificationCenter.default.removeObserver(obs) }
            state.disarmWatchdog()?.cancel()
            state.disarmFailoverTimer()?.cancel()
            state.cancelAllProbes().forEach { $0.timeoutItem.cancel() }
        }
        let (items, cancelMonitor) = lock.withLock { () -> ([DispatchWorkItem], (@Sendable () -> Void)?) in
            let pending = Array(reconnectWorkItemByEnv.values)
            reconnectWorkItemByEnv.removeAll(); reconnectTokenByEnv.removeAll()
            let cancel = networkMonitorCancel; networkMonitorCancel = nil
            return (pending, cancel)
        }
        items.forEach { $0.cancel() }
        cancelMonitor?()
    }
}
