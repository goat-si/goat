import Foundation

/// Machine status shown in the Machines sheet (RN `FleetMachineStatus`, fleetModel.ts:28).
public enum FleetMachineStatus: String, Sendable, Equatable, CaseIterable {
    case online
    case connecting
    case sleeping
    case offline
    case switchedOff
    case error
}

/// Health filter chips: All / Needs you / Online / Offline (fleetModel.ts:24).
public enum FleetHealthFilter: String, Sendable, Equatable, CaseIterable, Identifiable {
    case all
    case needsYou
    case online
    case offline

    public var id: String { rawValue }
}

/// One machine row (RN `FleetMachineSummary`, fleetModel.ts:30-43).
public struct FleetMachineSummary: Identifiable, Sendable, Equatable, Hashable {
    public let environmentId: String
    public let label: String
    public let status: FleetMachineStatus
    public let waitingCount: Int
    public let runningCount: Int
    public let displayUrl: String?

    public var id: String { environmentId }

    public init(
        environmentId: String,
        label: String,
        status: FleetMachineStatus,
        waitingCount: Int = 0,
        runningCount: Int = 0,
        displayUrl: String? = nil
    ) {
        self.environmentId = environmentId
        self.label = label
        self.status = status
        self.waitingCount = waitingCount
        self.runningCount = runningCount
        self.displayUrl = displayUrl
    }
}

public struct FleetCounts: Sendable, Equatable {
    public let total: Int
    public let online: Int
    public let needsYou: Int
    public let offline: Int
}

public enum FleetSwitcherSectionKind: String, Sendable, Equatable {
    case pinned
    case recent
    case all
}

/// List rows of the Machines sheet (RN `FleetSwitcherListItem`, fleetModel.ts:54-73).
public enum FleetSwitcherListItem: Identifiable, Sendable, Equatable {
    case section(FleetSwitcherSectionKind, count: Int)
    case allMachines(total: Int, online: Int)
    case machine(FleetMachineSummary, pinned: Bool, section: FleetSwitcherSectionKind, idPrefix: String)

    public var id: String {
        switch self {
        case .section(let kind, _):
            return "section:\(kind.rawValue)"
        case .allMachines:
            return "all_machines"
        case .machine(let machine, _, _, let idPrefix):
            return "\(idPrefix):\(machine.environmentId)"
        }
    }
}

/// Pure port of the RN fleet rules (fleetModel.ts:20-312). Views hold no filtering or sorting.
public enum FleetModel {
    public static let storageKey = "goat.fleet.ui.v1"
    public static let maxPinnedMachines = 5
    public static let maxRecentMachines = 5

    public static func needsYou(_ machine: FleetMachineSummary) -> Bool {
        machine.waitingCount > 0
    }

    /// Online filter: online or connecting (fleetModel.ts:101-103).
    public static func isOnline(_ machine: FleetMachineSummary) -> Bool {
        machine.status == .online || machine.status == .connecting
    }

    /// Offline filter and count: offline, sleeping, switched off, error (fleetModel.ts:105-112).
    public static func isOffline(_ machine: FleetMachineSummary) -> Bool {
        switch machine.status {
        case .offline, .sleeping, .switchedOff, .error:
            return true
        case .online, .connecting:
            return false
        }
    }

    /// 0 Needs you, 1 Online, 2 Connecting/Sleeping/Offline/Switched off, 3 Error (fleetModel.ts:118-123).
    public static func sortRank(_ machine: FleetMachineSummary) -> Int {
        if machine.waitingCount > 0 { return 0 }
        if machine.status == .online { return 1 }
        if machine.status == .error { return 3 }
        return 2
    }

    public static func areInFleetOrder(_ left: FleetMachineSummary, _ right: FleetMachineSummary) -> Bool {
        let rankDiff = sortRank(left) - sortRank(right)
        if rankDiff != 0 { return rankDiff < 0 }
        if left.waitingCount != right.waitingCount { return left.waitingCount > right.waitingCount }
        if left.runningCount != right.runningCount { return left.runningCount > right.runningCount }
        return left.label.localizedStandardCompare(right.label) == .orderedAscending
    }

    /// Header and chip counts. Online counts `online` only, not `connecting` (fleetModel.ts:136-151).
    public static func counts(_ machines: [FleetMachineSummary]) -> FleetCounts {
        var online = 0
        var needsYou = 0
        var offline = 0
        for machine in machines {
            if machine.status == .online { online += 1 }
            if machine.waitingCount > 0 { needsYou += 1 }
            if isOffline(machine) { offline += 1 }
        }
        return FleetCounts(total: machines.count, online: online, needsYou: needsYou, offline: offline)
    }

    public static func matches(_ machine: FleetMachineSummary, filter: FleetHealthFilter) -> Bool {
        switch filter {
        case .all:
            return true
        case .needsYou:
            return needsYou(machine)
        case .online:
            return isOnline(machine)
        case .offline:
            return isOffline(machine)
        }
    }

    /// Search matches label, id or display URL, case-insensitive (fleetModel.ts:169-189).
    public static func filterAndSort(
        _ machines: [FleetMachineSummary],
        query: String,
        filter: FleetHealthFilter,
        preserveOrder: Bool = false
    ) -> [FleetMachineSummary] {
        let normalized = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matching = machines.filter { machine in
            guard matches(machine, filter: filter) else { return false }
            if normalized.isEmpty { return true }
            return machine.label.lowercased().contains(normalized)
                || machine.environmentId.lowercased().contains(normalized)
                || (machine.displayUrl?.lowercased().contains(normalized) ?? false)
        }
        return preserveOrder ? matching : matching.sorted(by: areInFleetOrder)
    }

    /// Rows for the sheet (fleetModel.ts:191-312). Searching or filtering flattens the list into one
    /// unsectioned run; the unfiltered list shows Pinned, Recent and All machines sections.
    public static func listItems(
        _ machines: [FleetMachineSummary],
        query: String,
        filter: FleetHealthFilter,
        pinnedIds: [String],
        recentIds: [String],
        includeAllOption: Bool,
        preserveOrder: Bool = false
    ) -> [FleetSwitcherListItem] {
        let counts = counts(machines)
        let filtered = filterAndSort(machines, query: query, filter: filter, preserveOrder: preserveOrder)
        let pinnedSet = Set(pinnedIds.prefix(maxPinnedMachines))
        var items: [FleetSwitcherListItem] = []

        let isUnfiltered = query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && filter == .all
        if includeAllOption && isUnfiltered && !machines.isEmpty {
            items.append(.allMachines(total: counts.total, online: counts.online))
        }

        guard isUnfiltered else {
            for machine in filtered {
                items.append(.machine(machine, pinned: pinnedSet.contains(machine.environmentId), section: .all, idPrefix: "search"))
            }
            return items
        }

        var byId: [String: FleetMachineSummary] = [:]
        for machine in filtered {
            byId[machine.environmentId] = machine
        }

        var pinnedMachines: [FleetMachineSummary] = []
        for id in pinnedIds {
            if pinnedMachines.count >= maxPinnedMachines { break }
            if let found = byId[id] { pinnedMachines.append(found) }
        }

        var recentMachines: [FleetMachineSummary] = []
        for id in recentIds {
            if recentMachines.count >= maxRecentMachines { break }
            if pinnedSet.contains(id) { continue }
            if let found = byId[id] { recentMachines.append(found) }
        }

        if !pinnedMachines.isEmpty {
            items.append(.section(.pinned, count: pinnedMachines.count))
            for machine in pinnedMachines {
                items.append(.machine(machine, pinned: true, section: .pinned, idPrefix: "pinned"))
            }
        }
        if !recentMachines.isEmpty {
            items.append(.section(.recent, count: recentMachines.count))
            for machine in recentMachines {
                items.append(.machine(machine, pinned: false, section: .recent, idPrefix: "recent"))
            }
        }
        if !filtered.isEmpty {
            items.append(.section(.all, count: filtered.count))
            for machine in filtered {
                items.append(.machine(machine, pinned: pinnedSet.contains(machine.environmentId), section: .all, idPrefix: "all"))
            }
        }
        return items
    }

    /// The online standby offered when the hub is not online: not the hub, online, desktops before laptops
    /// (FleetSwitcherSheet.tsx:273-284).
    public static func offlineHubStandby(
        machines: [FleetMachineSummary],
        hubEnvironmentId: String?
    ) -> (hub: FleetMachineSummary, standby: FleetMachineSummary)? {
        guard let hubEnvironmentId,
              let hub = machines.first(where: { $0.environmentId == hubEnvironmentId }),
              hub.status != .online else { return nil }
        let candidates = machines.enumerated().filter { _, machine in
            machine.environmentId != hub.environmentId && machine.status == .online
        }
        let sorted = candidates.sorted { left, right in
            let leftSleep = MachineFormFactor.isSleepProne(left.element.label) ? 1 : 0
            let rightSleep = MachineFormFactor.isSleepProne(right.element.label) ? 1 : 0
            if leftSleep != rightSleep { return leftSleep < rightSleep }
            return left.offset < right.offset
        }
        guard let standby = sorted.first?.element else { return nil }
        return (hub, standby)
    }

    /// RN `QUIET_RESUME_MS` (`features/home/workspace-connection-status.ts:9`).
    public static let offlineHubQuietResumeDelayMs: UInt64 = 5_000

    /// RN `isSleepProneMachine` (`packages/goat2-client/src/hubPolicy.ts:20-42`).
    public static func isSleepProneMachine(name: String, machineKind: String? = nil) -> Bool {
        let normalizedKind = (machineKind ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if normalizedKind == "laptop" { return true }
        if ["desktop", "imac", "studio", "mini", "server", "linux", "cloud", "vm"].contains(normalizedKind) {
            return false
        }
        return MachineFormFactor.isSleepProne(name)
    }

    /// RN `selectHubEnvironmentId` (`features/connection/connectHubIntent.ts:37-47`).
    public static func selectHubEnvironmentId(
        environments: [OfflineHubBannerEnvironment],
        storedHubId: String?
    ) -> String? {
        if let storedHubId, let match = environments.first(where: { $0.environmentId == storedHubId }) {
            return match.environmentId
        }
        return environments.first?.environmentId
    }

    /// RN `standbyHubRecovery` (`features/home/workspace-connection-status.ts:38-51`).
    public static func standbyHubRecovery(
        preferredConnectionState: String?,
        probing: Bool
    ) -> StandbyHubRecovery {
        if preferredConnectionState == "connected" { return .back }
        if probing || preferredConnectionState == "connecting" || preferredConnectionState == "reconnecting" {
            return .checking
        }
        return .offline
    }

    /// Exact 1:1 port of RN `evaluateMobileOfflineHubRecovery` & Android `evaluateOfflineHubRecovery`
    /// (`packages/goat2-client/src/hubPolicy.ts:375-455`, `OfflineHubRecoveryBanner.kt:104-174`).
    public static func evaluateOfflineHubRecovery(
        catalogReady: Bool,
        environments: [OfflineHubBannerEnvironment],
        preferredHubId: String?,
        activeHubId: String? = nil,
        failedOver: Bool = false
    ) -> OfflineHubRecoveryState {
        guard catalogReady, !environments.isEmpty else {
            return OfflineHubRecoveryState(kind: .none)
        }
        guard let preferred = environments.first(where: { $0.environmentId == preferredHubId }) ?? environments.first else {
            return OfflineHubRecoveryState(kind: .none)
        }
        // If the phone itself is offline (all connections report "offline"), no machine is at fault.
        if environments.allSatisfy({ $0.connectionState == "offline" }) {
            return OfflineHubRecoveryState(kind: .none)
        }
        let preferredOnline = preferred.isEnabled && preferred.connectionState == "connected"
        if preferredOnline && !failedOver {
            return OfflineHubRecoveryState(kind: .none)
        }
        let onlineAlternatives = environments.filter { env in
            env.environmentId != preferred.environmentId
                && env.isEnabled
                && env.connectionState == "connected"
                && !env.serverUpdateRequired
        }
        let sortedStandbys = onlineAlternatives.enumerated().sorted { left, right in
            let leftSleep = isSleepProneMachine(name: left.element.label, machineKind: left.element.machineKind) ? 1 : 0
            let rightSleep = isSleepProneMachine(name: right.element.label, machineKind: right.element.machineKind) ? 1 : 0
            if leftSleep != rightSleep { return leftSleep < rightSleep }
            return left.offset < right.offset
        }.map(\.element)

        let activeStandby: OfflineHubBannerEnvironment? = if failedOver,
           let activeHubId, activeHubId != preferred.environmentId {
            onlineAlternatives.first(where: { $0.environmentId == activeHubId })
        } else {
            nil
        }

        if let activeStandby {
            return OfflineHubRecoveryState(
                kind: .failedOverToStandby,
                offlineHubId: preferred.environmentId,
                offlineHubLabel: preferred.label,
                activeStandby: activeStandby,
                recommendedStandby: activeStandby,
                onlineAlternatives: sortedStandbys
            )
        }

        if let recommended = sortedStandbys.first {
            return OfflineHubRecoveryState(
                kind: .hubOfflineStandbyAvailable,
                offlineHubId: preferred.environmentId,
                offlineHubLabel: preferred.label,
                activeStandby: nil,
                recommendedStandby: recommended,
                onlineAlternatives: sortedStandbys
            )
        }

        return OfflineHubRecoveryState(
            kind: .hubOfflineNoStandby,
            offlineHubId: preferred.environmentId,
            offlineHubLabel: preferred.label
        )
    }

    /// True when the phone is currently failed over to a standby Hub and the preferred Hub has returned online.
    public static func shouldFailbackToPreferredHub(
        preferredHubId: String?,
        environments: [OfflineHubBannerEnvironment],
        failedOver: Bool
    ) -> Bool {
        guard failedOver,
              let resolved = selectHubEnvironmentId(environments: environments, storedHubId: preferredHubId),
              let preferred = environments.first(where: { $0.environmentId == resolved }) else {
            return false
        }
        return preferred.isEnabled && preferred.connectionState == "connected"
    }
}

/// RN `OfflineHubBannerEnvironment` (`features/connection/OfflineHubRecoveryBanner.tsx:16-23`).
public struct OfflineHubBannerEnvironment: Identifiable, Sendable, Equatable {
    public let environmentId: String
    public let label: String
    public let isOnline: Bool
    public let isEnabled: Bool
    public let connectionState: String
    public let machineKind: String?
    public let serverUpdateRequired: Bool

    public var id: String { environmentId }

    public init(
        environmentId: String,
        label: String,
        isOnline: Bool,
        isEnabled: Bool = true,
        connectionState: String? = nil,
        machineKind: String? = nil,
        serverUpdateRequired: Bool = false
    ) {
        self.environmentId = environmentId
        self.label = label
        self.isOnline = isOnline
        self.isEnabled = isEnabled
        self.connectionState = connectionState ?? (isOnline ? "connected" : "error")
        self.machineKind = machineKind
        self.serverUpdateRequired = serverUpdateRequired
    }

    public static func from(_ summary: MachineSummary) -> OfflineHubBannerEnvironment {
        let state: String = switch summary.status {
        case .online, .degraded: "connected"
        case .connecting: "connecting"
        case .offline: "offline"
        case .authExpired: "error"
        }
        return OfflineHubBannerEnvironment(
            environmentId: summary.id,
            label: summary.name,
            isOnline: summary.status.countsAsOnline,
            isEnabled: true,
            connectionState: state
        )
    }

    public static func from(_ record: SettingsMachineRecord) -> OfflineHubBannerEnvironment {
        let state: String = if !record.enabled {
            "offline"
        } else {
            switch record.status {
            case .online, .degraded: "connected"
            case .connecting: "connecting"
            case .offline: "offline"
            case .authExpired: "error"
            }
        }
        return OfflineHubBannerEnvironment(
            environmentId: record.id,
            label: record.label,
            isOnline: record.enabled && record.isOnline,
            isEnabled: record.enabled,
            connectionState: state
        )
    }
}

public enum OfflineHubRecoveryKind: String, Sendable, Equatable {
    case none
    case hubOfflineStandbyAvailable
    case hubOfflineNoStandby
    case failedOverToStandby
}

public enum StandbyHubRecovery: String, Sendable, Equatable {
    case offline
    case checking
    case back
}

public struct OfflineHubRecoveryState: Sendable, Equatable {
    public let kind: OfflineHubRecoveryKind
    public let offlineHubId: String?
    public let offlineHubLabel: String?
    public let activeStandby: OfflineHubBannerEnvironment?
    public let recommendedStandby: OfflineHubBannerEnvironment?
    public let onlineAlternatives: [OfflineHubBannerEnvironment]

    public init(
        kind: OfflineHubRecoveryKind,
        offlineHubId: String? = nil,
        offlineHubLabel: String? = nil,
        activeStandby: OfflineHubBannerEnvironment? = nil,
        recommendedStandby: OfflineHubBannerEnvironment? = nil,
        onlineAlternatives: [OfflineHubBannerEnvironment] = []
    ) {
        self.kind = kind
        self.offlineHubId = offlineHubId
        self.offlineHubLabel = offlineHubLabel
        self.activeStandby = activeStandby
        self.recommendedStandby = recommendedStandby
        self.onlineAlternatives = onlineAlternatives
    }
}
