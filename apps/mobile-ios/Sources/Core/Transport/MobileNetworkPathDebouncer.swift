import Foundation
#if canImport(Network)
import Network
#endif

/// Normalized snapshot of an `NWPath` transition so roaming debounce, captive-portal detection,
/// and total network loss (`NWPath.Status.unsatisfied`) are 100% unit-testable without live OS paths.
struct MobileNetworkPathSnapshot: Sendable, Equatable {
    enum Status: String, Sendable, Equatable {
        case satisfied
        case unsatisfied
        case requiresConnection
    }

    let status: Status
    let isExpensive: Bool
    let isConstrained: Bool
    let interfaceNames: [String]
    let supportsIPv4: Bool
    let supportsIPv6: Bool
    let isCaptivePortalSuspected: Bool

    init(
        status: Status,
        isExpensive: Bool = false,
        isConstrained: Bool = false,
        interfaceNames: [String] = [],
        supportsIPv4: Bool = true,
        supportsIPv6: Bool = false,
        isCaptivePortalSuspected: Bool = false
    ) {
        self.status = status
        self.isExpensive = isExpensive
        self.isConstrained = isConstrained
        self.interfaceNames = interfaceNames.sorted()
        self.supportsIPv4 = supportsIPv4
        self.supportsIPv6 = supportsIPv6
        self.isCaptivePortalSuspected = isCaptivePortalSuspected
    }

    /// Coarse topology signature ignoring noisy dual-stack IPv4/IPv6 flapping when interface set & cost are unchanged.
    var topologySignature: String {
        "\(status.rawValue)|\(isExpensive)|\(isConstrained)|\(isCaptivePortalSuspected)|\(interfaceNames.joined(separator: ","))"
    }

    /// True when the path is likely behind a captive Wi-Fi portal or constrained route where tearing down
    /// working relay tunnels would break live sessions unnecessarily.
    var protectsWorkingRelayTunnels: Bool {
        isCaptivePortalSuspected || isConstrained || status == .requiresConnection
    }

    #if canImport(Network)
    static func from(_ path: NWPath) -> MobileNetworkPathSnapshot {
        let mappedStatus: Status = switch path.status {
        case .satisfied: .satisfied
        case .unsatisfied: .unsatisfied
        case .requiresConnection: .requiresConnection
        @unknown default: .unsatisfied
        }
        let interfaces = path.availableInterfaces.map(\.name).sorted()
        let captiveSuspected = mappedStatus == .requiresConnection
            || (mappedStatus == .satisfied && !path.isExpensive && !path.supportsDNS && !interfaces.isEmpty)
        return MobileNetworkPathSnapshot(
            status: mappedStatus,
            isExpensive: path.isExpensive,
            isConstrained: path.isConstrained,
            interfaceNames: interfaces,
            supportsIPv4: path.supportsIPv4,
            supportsIPv6: path.supportsIPv6,
            isCaptivePortalSuspected: captiveSuspected
        )
    }
    #endif
}

/// Debounces rapid `NWPath` transitions (Wi-Fi/Cellular handovers, IPv4/IPv6 dual-stack bring-up,
/// captive portal probes) and detects sustained total network loss (`.unsatisfied`, e.g., subway tunnels)
/// with 1:1 parity to Android's `PenRoamingRecoveryCoordinator`.
final class MobileNetworkPathDebouncer: @unchecked Sendable {
    static let defaultDebounceSeconds: TimeInterval = 0.35
    static let defaultLossConfirmSeconds: TimeInterval = 1.5

    private let lock = NSLock()
    private let queue: DispatchQueue
    private let debounceSeconds: TimeInterval
    private let lossConfirmSeconds: TimeInterval
    private let onSatisfiedChange: @Sendable (_ isExpensive: Bool, _ isCaptiveOrConstrained: Bool) -> Void
    private let onTotalNetworkLoss: @Sendable () -> Void

    private var hasObservedInitial = false
    private var lastSignature: String?
    private var isReportedOffline = false
    private var pendingSatisfiedItem: DispatchWorkItem?
    private var pendingSatisfiedGeneration: UInt64 = 0
    private var pendingLossItem: DispatchWorkItem?
    private var pendingLossGeneration: UInt64 = 0

    init(
        queue: DispatchQueue = DispatchQueue(label: "si.goat.native.live-client.network-debounce", qos: .utility),
        debounceSeconds: TimeInterval = MobileNetworkPathDebouncer.defaultDebounceSeconds,
        lossConfirmSeconds: TimeInterval = MobileNetworkPathDebouncer.defaultLossConfirmSeconds,
        onSatisfiedChange: @escaping @Sendable (_ isExpensive: Bool, _ isCaptiveOrConstrained: Bool) -> Void,
        onTotalNetworkLoss: @escaping @Sendable () -> Void
    ) {
        self.queue = queue
        self.debounceSeconds = max(0, debounceSeconds)
        self.lossConfirmSeconds = max(0, lossConfirmSeconds)
        self.onSatisfiedChange = onSatisfiedChange
        self.onTotalNetworkLoss = onTotalNetworkLoss
    }

    func observe(_ snapshot: MobileNetworkPathSnapshot) {
        let sig = snapshot.topologySignature
        let workToCancel: [DispatchWorkItem]
        let toSchedule: (item: DispatchWorkItem, delay: TimeInterval)?
        let fireNow: (@Sendable () -> Void)?

        (workToCancel, toSchedule, fireNow) = lock.withLock {
            if !hasObservedInitial {
                hasObservedInitial = true
                lastSignature = sig
                if snapshot.status == .unsatisfied {
                    return scheduleLossLocked()
                }
                return ([], nil, nil)
            }

            if snapshot.status == .unsatisfied {
                lastSignature = sig
                return scheduleLossLocked()
            }

            // `.satisfied` or `.requiresConnection` arrived: cancel any pending total-loss grace timer.
            var cancelled: [DispatchWorkItem] = []
            if let loss = pendingLossItem {
                cancelled.append(loss)
                pendingLossItem = nil
                pendingLossGeneration &+= 1
            }

            let wasOffline = isReportedOffline
            let changed = wasOffline || lastSignature != sig
            lastSignature = sig

            guard snapshot.status == .satisfied else {
                // `.requiresConnection` (e.g., captive login required): never tear down working relay tunnels.
                if let sat = pendingSatisfiedItem {
                    cancelled.append(sat)
                    pendingSatisfiedItem = nil
                    pendingSatisfiedGeneration &+= 1
                }
                return (cancelled, nil, nil)
            }

            guard changed else { return (cancelled, nil, nil) }

            if let prev = pendingSatisfiedItem {
                cancelled.append(prev)
                pendingSatisfiedItem = nil
            }
            pendingSatisfiedGeneration &+= 1
            let generation = pendingSatisfiedGeneration
            let expensive = snapshot.isExpensive
            let captiveOrConstrained = snapshot.protectsWorkingRelayTunnels

            if debounceSeconds <= 0 {
                isReportedOffline = false
                return (cancelled, nil, { [onSatisfiedChange] in onSatisfiedChange(expensive, captiveOrConstrained) })
            }
            let item = DispatchWorkItem { [weak self] in
                self?.fireSatisfiedIfCurrent(generation: generation, isExpensive: expensive, isCaptiveOrConstrained: captiveOrConstrained)
            }
            pendingSatisfiedItem = item
            return (cancelled, (item, debounceSeconds), nil)
        }

        workToCancel.forEach { $0.cancel() }
        if let fireNow {
            fireNow()
        } else if let toSchedule {
            queue.asyncAfter(deadline: .now() + toSchedule.delay, execute: toSchedule.item)
        }
    }

    func cancel() {
        let items: [DispatchWorkItem] = lock.withLock {
            var all: [DispatchWorkItem] = []
            if let sat = pendingSatisfiedItem { all.append(sat); pendingSatisfiedItem = nil }
            if let loss = pendingLossItem { all.append(loss); pendingLossItem = nil }
            pendingSatisfiedGeneration &+= 1
            pendingLossGeneration &+= 1
            return all
        }
        items.forEach { $0.cancel() }
    }

    private func scheduleLossLocked() -> ([DispatchWorkItem], (DispatchWorkItem, TimeInterval)?, (@Sendable () -> Void)?) {
        var cancelled: [DispatchWorkItem] = []
        if let sat = pendingSatisfiedItem {
            cancelled.append(sat)
            pendingSatisfiedItem = nil
            pendingSatisfiedGeneration &+= 1
        }
        if isReportedOffline || pendingLossItem != nil {
            return (cancelled, nil, nil)
        }
        pendingLossGeneration &+= 1
        let generation = pendingLossGeneration
        if lossConfirmSeconds <= 0 {
            isReportedOffline = true
            return (cancelled, nil, onTotalNetworkLoss)
        }
        let item = DispatchWorkItem { [weak self] in
            self?.fireLossIfCurrent(generation: generation)
        }
        pendingLossItem = item
        return (cancelled, (item, lossConfirmSeconds), nil)
    }

    private func fireSatisfiedIfCurrent(generation: UInt64, isExpensive: Bool, isCaptiveOrConstrained: Bool) {
        let shouldFire = lock.withLock { () -> Bool in
            guard pendingSatisfiedGeneration == generation, pendingSatisfiedItem != nil else { return false }
            pendingSatisfiedItem = nil
            isReportedOffline = false
            return true
        }
        if shouldFire { onSatisfiedChange(isExpensive, isCaptiveOrConstrained) }
    }

    private func fireLossIfCurrent(generation: UInt64) {
        let shouldFire = lock.withLock { () -> Bool in
            guard pendingLossGeneration == generation, pendingLossItem != nil else { return false }
            pendingLossItem = nil
            isReportedOffline = true
            return true
        }
        if shouldFire { onTotalNetworkLoss() }
    }
}
