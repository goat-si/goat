import Foundation
#if canImport(Network)
import Network
#endif
#if canImport(UIKit)
import UIKit
#endif

/// A phone that changes cell towers reports many path changes within moments. This waits until they end and passes the last one on,
/// once, when it differs from the one the connections were made on.
final class LivePathChangeDebouncer: @unchecked Sendable {
    struct Path: Equatable, Sendable {
        let isSatisfied: Bool, isExpensive: Bool, signature: String
    }

    /// The same wait as on Android.
    static let settleSeconds: TimeInterval = 0.35
    /// Changes that never end are passed on after this long.
    static let longestSeconds: TimeInterval = 1.4

    private let queue: DispatchQueue, settle: TimeInterval, longest: TimeInterval
    private let onChange: @Sendable (_ isExpensive: Bool) -> Void
    private let timer = LiveOneShotTimer()
    private let lock = NSLock()
    private var settled: Path?, latest: Path?, firstChangeNs: UInt64?

    init(
        queue: DispatchQueue, settle: TimeInterval = LivePathChangeDebouncer.settleSeconds,
        longest: TimeInterval = LivePathChangeDebouncer.longestSeconds, onChange: @escaping @Sendable (_ isExpensive: Bool) -> Void
    ) {
        self.queue = queue
        self.settle = settle
        self.longest = longest
        self.onChange = onChange
    }

    func note(_ path: Path) {
        let nowNs = DispatchTime.now().uptimeNanoseconds
        let delay: TimeInterval? = lock.withLock {
            // The first path is the one the app started on.
            guard settled != nil else { settled = path; latest = path; return nil }
            guard latest != path else { return nil }
            latest = path
            let first = firstChangeNs ?? nowNs
            firstChangeNs = first
            return min(settle, max(0, longest - Double(nowNs &- first) / 1_000_000_000))
        }
        guard let delay else { return }
        timer.arm(on: queue, after: delay) { [weak self] in self?.pass() }
    }

    func cancel() { timer.cancel() }

    private func pass() {
        let changed = lock.withLock { () -> Path? in
            firstChangeNs = nil
            guard let latest, latest != settled else { return nil }
            settled = latest
            return latest
        }
        if let changed, changed.isSatisfied { onChange(changed.isExpensive) }
    }
}

extension LiveGoatCoreClient {
    func startNetworkPathMonitoring() {
        #if canImport(UIKit)
        let observer = NotificationCenter.default.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: nil) { [weak self] _ in
            self?.handleSceneDidEnterBackground()
        }
        if let prev = roamingState.setBackgroundObserver(observer) { NotificationCenter.default.removeObserver(prev) }
        #endif
        #if canImport(Network)
        let monitor = NWPathMonitor(), queue = DispatchQueue(label: "si.goat.native.live-client.network-monitor", qos: .utility)
        let changes = LivePathChangeDebouncer(queue: queue) { [weak self] isExpensive in self?.handleNetworkPathSatisfied(isExpensive: isExpensive) }
        monitor.pathUpdateHandler = { path in
            let interfaces = path.availableInterfaces.map(\.name).sorted().joined(separator: ",")
            changes.note(.init(
                isSatisfied: path.status == .satisfied, isExpensive: path.isExpensive,
                signature: "\(path.status)|\(path.isExpensive)|\(path.isConstrained)|\(interfaces)"
            ))
        }
        monitor.start(queue: queue)
        lock.withLock { networkMonitorCancel = { monitor.cancel(); changes.cancel() } }
        #endif
    }

    public func handleNetworkPathSatisfied() { handleNetworkPathSatisfied(isExpensive: nil) }

    /// The phone is on another network. A burst of changes arrives here once.
    public func handleNetworkPathSatisfied(isExpensive: Bool?) {
        let nowMs = Self.epochMs()
        if let sup = bridge as? any NativeSupervisorBridgeProtocol {
            if let core = linkBridge, core.hasCoreLinkHealth { core.onNetworkPathChange(nowMs: nowMs) } else { sup.syncSupervisorNetworkPathChanged(nowMs: nowMs) }
            _ = socketGovernor.resetHubFailoverFailures(nowMs: nowMs)
        }
        resetPenPathsForRoaming(reason: "network-changed")
        if isEffectivelyBackgrounded() {
            roamingState.markNetworkChangedWhileBackgrounded(isExpensive: isExpensive)
            GoatCoreLog.info("Network path changed while backgrounded; deferring redial until foreground")
            return
        }
        reconnectQueue.async { [weak self] in
            guard let self, !self.isEffectivelyBackgrounded() else { return }
            // A socket that opens from here on already runs over the new network.
            let before = self.lock.withLock { self.socketIDByEnv }
            self.cancelAllPendingDialsForFreshRace(reason: "network-changed")
            self.retryOfflineMachinesOnReconnectQueue(reason: "network-changed")
            // A socket opened over the old network can look connected and be dead. The answer to a question that left before the change
            // says nothing about it now, so each socket is asked again.
            if let core = self.linkBridge, core.hasCoreLinkHealth { _ = core.takeDueProbes() }
            self.probeConnectedSocketsOnReconnectQueue(reason: "network-changed")
            // Whichever answers first carries on. The old one keeps its subscriptions until then.
            if isExpensive == false { self.replaceRelaySocketsForDirectRoute() }
            for (environmentID, socketID) in before { self.dialReplacement(environmentID: environmentID, beside: socketID, reason: .pathChange) }
            self.scheduleFailoverDeadlineTimerIfNeeded()
            self.scheduleLinkDeadlineIfNeeded()
            self.armForegroundReconnectWatchdogIfNeeded()
        }
    }

    /// Dials the direct route beside each socket that runs over a relay.
    func replaceRelaySocketsForDirectRoute() {
        guard let roaming = bridge as? any PenRoamingBridgeProtocol else { return }
        for (environmentID, socketID) in lock.withLock({ socketIDByEnv }) where roaming.isSocketOnRelay(socketID: socketID) {
            dialReplacement(environmentID: environmentID, beside: socketID, reason: .directRoute)
        }
    }
}
