import Foundation

/// Machine form factor from its name (RN packages/goat2-client/src/hubPolicy.ts:7-42).
public enum MachineFormFactor: String, Sendable, Equatable {
    case laptop
    case desktop
    case server
    case unknown

    private static let laptopPattern = #"\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b"#
    private static let desktopPattern = #"\b(mac\s*studio|mac\s*mini|mac\s*pro|imac|desktop|workstation|studio)\b"#
    private static let serverPattern = #"\b(server|linux|ubuntu|debian|fedora|arch|nixos|vm|vps|cloud|node|box|rack|homelab|nas|docker|lidge|pen-cc)\b"#

    public static func classify(name: String, machineKind: String? = nil) -> MachineFormFactor {
        let kind = (machineKind ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if kind == "laptop" { return .laptop }
        if ["desktop", "imac", "studio", "mini"].contains(kind) { return .desktop }
        if ["server", "linux", "cloud", "vm"].contains(kind) { return .server }
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if matches(trimmed, laptopPattern) { return .laptop }
        if matches(trimmed, desktopPattern) { return .desktop }
        if matches(trimmed, serverPattern) { return .server }
        return .unknown
    }

    /// True when promoting this machine to Hub should warn that laptops sleep when closed.
    public static func isSleepProne(_ name: String, machineKind: String? = nil) -> Bool {
        classify(name: name, machineKind: machineKind) == .laptop
    }

    private static func matches(_ text: String, _ pattern: String) -> Bool {
        text.range(of: pattern, options: [.regularExpression, .caseInsensitive]) != nil
    }
}

extension FleetMachineSummary {
    /// Maps the native workspace machine into a Machines sheet row. Native statuses map to the RN
    /// connection states (fleetModel.ts:75-95): degraded is still connected, an expired session is an error.
    /// Counts come from the machine's loaded threads: running threads are "working", threads waiting on an
    /// approval are "needs you".
    public static func fleet(from machine: MachineSummary, threads: [ThreadSummary]) -> FleetMachineSummary {
        let status: FleetMachineStatus
        switch machine.status {
        case .online, .degraded:
            status = .online
        case .connecting:
            status = .connecting
        case .offline:
            status = .offline
        case .authExpired:
            status = .error
        }
        let mine = threads.filter { $0.machineID == machine.id }
        return FleetMachineSummary(
            environmentId: machine.id,
            label: machine.name,
            status: status,
            waitingCount: mine.filter { $0.runState == .needsApproval }.count,
            runningCount: mine.filter { $0.runState == .running }.count,
            displayUrl: machine.hostAddress.isEmpty ? nil : machine.hostAddress
        )
    }

    public static func fleet(from machines: [MachineSummary], threads: [ThreadSummary]) -> [FleetMachineSummary] {
        machines.map { fleet(from: $0, threads: threads) }
    }
}
