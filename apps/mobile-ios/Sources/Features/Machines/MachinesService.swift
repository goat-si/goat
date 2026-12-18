import Foundation

/// Typed async service boundary for the M4-C Machines & Connections surface.
public protocol MachinesServiceProtocol: Sendable {
    func loadMachines() async throws -> MachinesSnapshot
    func selectMachine(id: String) async throws -> MachinesSnapshot
    func setHomeMachine(id: String) async throws -> MachinesSnapshot
    func reconnectMachine(id: String) async throws -> MachinesSnapshot
    func forgetMachine(id: String) async throws -> MachinesSnapshot
    func reAddMachine(id: String) async throws -> MachinesSnapshot
}

/// Fail-closed default used when M1-INT UniFFI native bindings are not attached.
public struct UnconfiguredMachinesService: MachinesServiceProtocol {
    public init() {}

    public func loadMachines() async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "loadMachines")
    }

    public func selectMachine(id: String) async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "selectMachine(\(id))")
    }

    public func setHomeMachine(id: String) async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setHomeMachine(\(id))")
    }

    public func reconnectMachine(id: String) async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "reconnectMachine(\(id))")
    }

    public func forgetMachine(id: String) async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "forgetMachine(\(id))")
    }

    public func reAddMachine(id: String) async throws -> MachinesSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "reAddMachine(\(id))")
    }
}

/// Enforces `BootstrapCutoverGate` before EVERY Machines & Connections read or write (fail-closed).
public final class CutoverGatedMachinesService: MachinesServiceProtocol, Sendable {
    private let underlying: any MachinesServiceProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any MachinesServiceProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public func loadMachines() async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "loading machines")
        return try await underlying.loadMachines()
    }

    public func selectMachine(id: String) async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "selecting machine")
        return try await underlying.selectMachine(id: id)
    }

    public func setHomeMachine(id: String) async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "setting home machine")
        return try await underlying.setHomeMachine(id: id)
    }

    public func reconnectMachine(id: String) async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "reconnecting machine")
        return try await underlying.reconnectMachine(id: id)
    }

    public func forgetMachine(id: String) async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "forgetting machine")
        return try await underlying.forgetMachine(id: id)
    }

    public func reAddMachine(id: String) async throws -> MachinesSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "re-adding machine")
        return try await underlying.reAddMachine(id: id)
    }
}

/// Deterministic stateful Machines & Connections service for previews and tests.
public final class PreviewMachinesService: MachinesServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: MachinesSnapshot
    public var forcedError: M4CServiceError?

    public init(snapshot: MachinesSnapshot = PreviewMachinesService.defaultSnapshot) {
        self.snapshot = snapshot
    }

    public static var defaultSnapshot: MachinesSnapshot {
        MachinesSnapshot(
            hosts: [
                MachineHostItem(
                    id: "host-mac-studio",
                    name: "mac-studio",
                    hostAddress: "192.168.1.42:8443",
                    osLabel: "macOS 15.4 · Apple M2 Ultra",
                    routeKind: .directLAN,
                    status: .online,
                    latencyMillis: 8,
                    isSelected: true,
                    isHomeHost: true,
                    activeBotCount: 3,
                    activeThreadCount: 7,
                    lastSeenLabel: "Just now"
                ),
                MachineHostItem(
                    id: "host-cc-05",
                    name: "cc-linux-05",
                    hostAddress: "100.84.12.5:8443",
                    osLabel: "Ubuntu 24.04 · x86_64",
                    routeKind: .tailscaleDirect,
                    status: .online,
                    latencyMillis: 24,
                    isSelected: false,
                    isHomeHost: false,
                    activeBotCount: 2,
                    activeThreadCount: 4,
                    lastSeenLabel: "Just now"
                ),
                MachineHostItem(
                    id: "host-gpu-relay",
                    name: "gpu-worker-02",
                    hostAddress: "relay.goat.si/node-gpu02",
                    osLabel: "Ubuntu 24.04 · RTX 4090",
                    routeKind: .penRelay,
                    status: .degraded,
                    latencyMillis: 86,
                    isSelected: false,
                    isHomeHost: false,
                    activeBotCount: 1,
                    activeThreadCount: 2,
                    lastSeenLabel: "1m ago"
                ),
                MachineHostItem(
                    id: "host-mbp-travel",
                    name: "mbp-travel",
                    hostAddress: "100.84.19.11:8443",
                    osLabel: "macOS 15.4 · Apple M4 Max",
                    routeKind: .tailscaleDirect,
                    status: .offline,
                    latencyMillis: nil,
                    isSelected: false,
                    isHomeHost: false,
                    activeBotCount: 0,
                    activeThreadCount: 1,
                    lastSeenLabel: "3h ago"
                ),
            ],
            forgottenHosts: [],
            isOffline: false
        )
    }

    private func throwIfForced() throws {
        if let err = lock.withLock({ forcedError }) {
            throw err
        }
    }

    public func loadMachines() async throws -> MachinesSnapshot {
        try throwIfForced()
        return lock.withLock { snapshot }
    }

    public func selectMachine(id: String) async throws -> MachinesSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.hosts.contains(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Machine \(id)")
            }
            let updated = snapshot.hosts.map { host in
                host.updating(isSelected: host.id == id)
            }
            snapshot = MachinesSnapshot(
                hosts: updated,
                forgottenHosts: snapshot.forgottenHosts,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }

    public func setHomeMachine(id: String) async throws -> MachinesSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.hosts.contains(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Machine \(id)")
            }
            let updated = snapshot.hosts.map { host in
                host.updating(isHomeHost: host.id == id)
            }
            snapshot = MachinesSnapshot(
                hosts: updated,
                forgottenHosts: snapshot.forgottenHosts,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }

    public func reconnectMachine(id: String) async throws -> MachinesSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.hosts.contains(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Machine \(id)")
            }
            let updated = snapshot.hosts.map { host -> MachineHostItem in
                guard host.id == id else { return host }
                let nextLatency: Int
                switch host.routeKind {
                case .directLAN: nextLatency = 9
                case .tailscaleDirect: nextLatency = 26
                case .penRelay: nextLatency = 54
                }
                return host.updating(
                    status: .online,
                    latencyMillis: .some(nextLatency),
                    lastSeenLabel: "Just now"
                )
            }
            snapshot = MachinesSnapshot(
                hosts: updated,
                forgottenHosts: snapshot.forgottenHosts,
                isOffline: false
            )
            return snapshot
        }
    }

    public func forgetMachine(id: String) async throws -> MachinesSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard let removed = snapshot.hosts.first(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Machine \(id)")
            }
            var remaining = snapshot.hosts.filter { $0.id != id }
            if removed.isSelected, let first = remaining.first {
                remaining = remaining.map { $0.updating(isSelected: $0.id == first.id) }
            }
            if removed.isHomeHost, let first = remaining.first {
                remaining = remaining.map { $0.updating(isHomeHost: $0.id == first.id) }
            }
            let detached = removed.updating(
                status: .offline,
                latencyMillis: .some(nil),
                isSelected: false,
                isHomeHost: false,
                lastSeenLabel: "Forgotten"
            )
            let nextForgotten = [detached] + snapshot.forgottenHosts.filter { $0.id != id }
            snapshot = MachinesSnapshot(
                hosts: remaining,
                forgottenHosts: nextForgotten,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }

    public func reAddMachine(id: String) async throws -> MachinesSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard let restored = snapshot.forgottenHosts.first(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Forgotten machine \(id)")
            }
            let nextLatency: Int
            switch restored.routeKind {
            case .directLAN: nextLatency = 10
            case .tailscaleDirect: nextLatency = 28
            case .penRelay: nextLatency = 58
            }
            let active = restored.updating(
                status: .online,
                latencyMillis: .some(nextLatency),
                isSelected: snapshot.hosts.isEmpty,
                isHomeHost: snapshot.hosts.isEmpty,
                lastSeenLabel: "Re-added just now"
            )
            let nextHosts = snapshot.hosts + [active]
            let nextForgotten = snapshot.forgottenHosts.filter { $0.id != id }
            snapshot = MachinesSnapshot(
                hosts: nextHosts,
                forgottenHosts: nextForgotten,
                isOffline: snapshot.isOffline
            )
            return snapshot
        }
    }
}
