import Foundation

/// Detailed host entry projected for the M4-C Machines & Connections catalog.
public struct MachineHostItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let hostAddress: String
    public let osLabel: String
    public let routeKind: ConnectionRouteKind
    public let status: MachineConnectionStatus
    public let latencyMillis: Int?
    public let isSelected: Bool
    public let isHomeHost: Bool
    public let activeBotCount: Int
    public let activeThreadCount: Int
    public let lastSeenLabel: String

    public init(
        id: String,
        name: String,
        hostAddress: String,
        osLabel: String,
        routeKind: ConnectionRouteKind,
        status: MachineConnectionStatus,
        latencyMillis: Int?,
        isSelected: Bool,
        isHomeHost: Bool,
        activeBotCount: Int,
        activeThreadCount: Int,
        lastSeenLabel: String
    ) {
        self.id = id
        self.name = name
        self.hostAddress = hostAddress
        self.osLabel = osLabel
        self.routeKind = routeKind
        self.status = status
        self.latencyMillis = latencyMillis
        self.isSelected = isSelected
        self.isHomeHost = isHomeHost
        self.activeBotCount = activeBotCount
        self.activeThreadCount = activeThreadCount
        self.lastSeenLabel = lastSeenLabel
    }

    public var statusDisplayLabel: String {
        switch status {
        case .online: return "Online"
        case .connecting: return "Connecting"
        case .degraded: return "Degraded"
        case .offline: return "Offline"
        case .authExpired: return "Auth Expired"
        }
    }

    public func updating(
        routeKind: ConnectionRouteKind? = nil,
        status: MachineConnectionStatus? = nil,
        latencyMillis: Int?? = nil,
        isSelected: Bool? = nil,
        isHomeHost: Bool? = nil,
        lastSeenLabel: String? = nil
    ) -> MachineHostItem {
        MachineHostItem(
            id: id,
            name: name,
            hostAddress: hostAddress,
            osLabel: osLabel,
            routeKind: routeKind ?? self.routeKind,
            status: status ?? self.status,
            latencyMillis: latencyMillis ?? self.latencyMillis,
            isSelected: isSelected ?? self.isSelected,
            isHomeHost: isHomeHost ?? self.isHomeHost,
            activeBotCount: activeBotCount,
            activeThreadCount: activeThreadCount,
            lastSeenLabel: lastSeenLabel ?? self.lastSeenLabel
        )
    }
}

public struct MachinesSnapshot: Sendable, Equatable {
    public let hosts: [MachineHostItem]
    public let forgottenHosts: [MachineHostItem]
    public let isOffline: Bool

    public init(
        hosts: [MachineHostItem],
        forgottenHosts: [MachineHostItem] = [],
        isOffline: Bool = false
    ) {
        self.hosts = hosts
        self.forgottenHosts = forgottenHosts
        self.isOffline = isOffline
    }

    public var onlineCount: Int {
        hosts.filter { $0.status == .online }.count
    }

    public var homeHost: MachineHostItem? {
        hosts.first(where: \.isHomeHost)
    }

    public var selectedHost: MachineHostItem? {
        hosts.first(where: \.isSelected)
    }
}

public enum MachinesFilterOption: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all = "All"
    case online = "Online"
    case direct = "Direct"
    case relay = "Relay"

    public var id: String { rawValue }
}

public enum MachinesLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(MachinesSnapshot)
    case failed(String)
}

public enum PendingMachineConfirmation: Identifiable, Sendable, Equatable {
    case forgetHost(id: String, name: String, isHomeHost: Bool)

    public var id: String {
        switch self {
        case .forgetHost(let id, _, _):
            return "forget:\(id)"
        }
    }

    public var title: String {
        switch self {
        case .forgetHost(_, let name, _):
            return "Forget \(name)?"
        }
    }

    public var message: String {
        switch self {
        case .forgetHost(_, let name, let isHome):
            let homeNotice = isHome
                ? " Home host designation will move to the next available machine."
                : ""
            return "Local pairing state for \(name) will be detached from active connections.\(homeNotice) You can re-add it from Recently Forgotten or pair again."
        }
    }

    public var confirmButtonTitle: String {
        switch self {
        case .forgetHost:
            return "Forget Machine"
        }
    }
}
