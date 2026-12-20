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
    /// Counts come from the machine's loaded threads (`FleetLoadedThreadCounts`). RN replaces them with the
    /// core shell summary for machines that are not live (`useFleetMachines.ts:317-366`); that source is not wired
    /// on iOS yet, and it would replace `counts` here.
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
        let counts = FleetLoadedThreadCounts(threads: threads, machineID: machine.id)
        return FleetMachineSummary(
            environmentId: machine.id,
            label: machine.name,
            status: status,
            waitingCount: machine.waitingCount ?? counts.waiting,
            runningCount: machine.runningCount ?? counts.running,
            displayUrl: machine.hostAddress.isEmpty ? nil : machine.hostAddress
        )
    }

    public static func fleet(from machines: [MachineSummary], threads: [ThreadSummary]) -> [FleetMachineSummary] {
        machines.map { fleet(from: $0, threads: threads) }
    }
}

/// Waiting and running counts from the threads loaded for one machine, RN `computeFleetActivityCounts`
/// (`fleetModel.ts:404-436`) over the host's thread status.
public struct FleetLoadedThreadCounts: Equatable, Sendable {
    public let waiting: Int
    public let running: Int

    public init(threads: [ThreadSummary], machineID: String) {
        var waiting = 0
        var running = 0
        for thread in threads where thread.machineID == machineID && !thread.isArchived {
            switch Self.activity(of: thread.status) {
            case .waiting: waiting += 1
            case .running: running += 1
            case nil: break
            }
        }
        self.waiting = waiting
        self.running = running
    }

    enum Activity: Equatable { case waiting, running }

    /// RN `isFleetThreadWaiting` (`fleetModel.ts:370-379`): a pending approval or question waits on you.
    /// RN `isThreadWorking` (`fleetModel.ts:381-397`, `threadInbox.ts:21-35`): a live or idle runtime is running.
    /// The list status `waiting` is a run blocked on a child, a held start or an idle runtime
    /// (`threadListPriority.ts:47-58`), so it counts as running. A guest message (`request`,
    /// `threadListPriority.ts:44-46`) is not in RN's waiting rule and does not show a live run.
    static func activity(of status: ThreadListStatus) -> Activity? {
        switch status {
        case .approval, .input: .waiting
        case .working, .waiting: .running
        case .request, .failed, .limited, .ready: nil
        }
    }
}
