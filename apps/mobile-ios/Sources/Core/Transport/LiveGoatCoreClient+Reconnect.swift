import Foundation
#if canImport(Network)
import Network
#endif

/// Foreground lifecycle hook implemented by `LiveGoatCoreClient` (and safely forwarded through
/// `CutoverGatedGoatCoreClient` / `DeferredLiveGoatCoreClient` without bypassing Keychain cutover)
/// so returning to the foreground immediately retries any offline paired machines.
public protocol LiveReconnectLifecycleClient: AnyObject, Sendable {
    func handleSceneDidBecomeActive()
}

extension CutoverGatedGoatCoreClient: LiveReconnectLifecycleClient {
    public func handleSceneDidBecomeActive() {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LiveReconnectLifecycleClient)?.handleSceneDidBecomeActive()
    }
}

extension LiveGoatCoreClient: LiveReconnectLifecycleClient {
    public func handleSceneDidBecomeActive() {
        retryOfflineMachinesImmediately(reason: "foreground")
    }

    public func handleNetworkPathSatisfied() {
        retryOfflineMachinesImmediately(reason: "network-changed")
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
    func connectMachinesWithStagger(_ machines: [PersistedPairedMachineRecord], immediateWaveSize: Int = 4) {
        guard !machines.isEmpty else { return }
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
            guard let self else { return }
            let machines: [PersistedPairedMachineRecord] = self.lock.withLock {
                var targets: [PersistedPairedMachineRecord] = []
                for envID in self.machineOrder {
                    guard let rec = self.pairedMachines[envID],
                          !self.revokedEnvIDs.contains(envID),
                          self.socketIDByEnv[envID] == nil,
                          self.pendingSocketIDByEnv[envID] == nil else {
                        continue
                    }
                    self.reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                    self.reconnectTokenByEnv.removeValue(forKey: envID)
                    self.reconnectAttemptByEnv[envID] = 0
                    targets.append(rec)
                }
                return targets
            }
            guard !machines.isEmpty else { return }
            GoatCoreLog.info("Immediate Pen reconnect triggered reason=\(reason) machines=\(machines.count)")
            self.connectMachinesWithStagger(machines)
        }
    }

    func startNetworkPathMonitoring() {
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
            self?.handleNetworkPathSatisfied()
        }
        monitor.start(queue: queue)
        lock.withLock {
            networkMonitorCancel = { monitor.cancel() }
        }
        #endif
    }

    func stopReconnectAndNetworkMonitoring() {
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
