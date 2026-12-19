import Foundation

public enum FleetAgentStatus: String, CaseIterable, Sendable, Equatable, Codable {
    case running = "Running"
    case paused = "Paused"
    case needsAttention = "Needs Attention"
    case idle = "Idle"
    case offline = "Offline"
}

public enum FleetRoutineStatus: String, CaseIterable, Sendable, Equatable, Codable {
    case active = "Active"
    case paused = "Paused"
    case failed = "Failed"
}

public struct FleetAgentItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let roleSummary: String
    public let machineName: String
    public let ownerLabel: String
    public let isMyAgent: Bool
    public let status: FleetAgentStatus
    public let activeRunsCount: Int
    public let modelLabel: String
    public let lastActivityLabel: String

    public init(
        id: String,
        name: String,
        roleSummary: String,
        machineName: String,
        ownerLabel: String,
        isMyAgent: Bool,
        status: FleetAgentStatus,
        activeRunsCount: Int,
        modelLabel: String,
        lastActivityLabel: String
    ) {
        self.id = id
        self.name = name
        self.roleSummary = roleSummary
        self.machineName = machineName
        self.ownerLabel = ownerLabel
        self.isMyAgent = isMyAgent
        self.status = status
        self.activeRunsCount = activeRunsCount
        self.modelLabel = modelLabel
        self.lastActivityLabel = lastActivityLabel
    }

    public var isPaused: Bool { status == .paused }

    public func withStatus(_ next: FleetAgentStatus, lastActivityLabel: String? = nil) -> FleetAgentItem {
        FleetAgentItem(
            id: id,
            name: name,
            roleSummary: roleSummary,
            machineName: machineName,
            ownerLabel: ownerLabel,
            isMyAgent: isMyAgent,
            status: next,
            activeRunsCount: next == .paused ? 0 : max(activeRunsCount, next == .running ? 1 : 0),
            modelLabel: modelLabel,
            lastActivityLabel: lastActivityLabel ?? self.lastActivityLabel
        )
    }
}

public struct ScheduledRoutineItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let botID: String
    public let botName: String
    public let machineName: String
    public let cadenceLabel: String
    public let nextRunLabel: String
    public let lastOutcomeLabel: String
    public let status: FleetRoutineStatus
    public let isMyAgent: Bool

    public init(
        id: String,
        name: String,
        botID: String,
        botName: String,
        machineName: String,
        cadenceLabel: String,
        nextRunLabel: String,
        lastOutcomeLabel: String,
        status: FleetRoutineStatus,
        isMyAgent: Bool
    ) {
        self.id = id
        self.name = name
        self.botID = botID
        self.botName = botName
        self.machineName = machineName
        self.cadenceLabel = cadenceLabel
        self.nextRunLabel = nextRunLabel
        self.lastOutcomeLabel = lastOutcomeLabel
        self.status = status
        self.isMyAgent = isMyAgent
    }

    public var isPaused: Bool { status == .paused }

    public func updating(
        status: FleetRoutineStatus? = nil,
        nextRunLabel: String? = nil,
        lastOutcomeLabel: String? = nil
    ) -> ScheduledRoutineItem {
        ScheduledRoutineItem(
            id: id,
            name: name,
            botID: botID,
            botName: botName,
            machineName: machineName,
            cadenceLabel: cadenceLabel,
            nextRunLabel: nextRunLabel ?? self.nextRunLabel,
            lastOutcomeLabel: lastOutcomeLabel ?? self.lastOutcomeLabel,
            status: status ?? self.status,
            isMyAgent: isMyAgent
        )
    }
}

public struct FleetControlSnapshot: Sendable, Equatable {
    public let agents: [FleetAgentItem]
    public let routines: [ScheduledRoutineItem]
    public let isOffline: Bool

    public init(
        agents: [FleetAgentItem],
        routines: [ScheduledRoutineItem],
        isOffline: Bool = false
    ) {
        self.agents = agents
        self.routines = routines
        self.isOffline = isOffline
    }

    public var runningAgentCount: Int {
        agents.filter { $0.status == .running }.count
    }

    public var pausedAgentCount: Int {
        agents.filter { $0.status == .paused }.count
    }

    public var activeRoutineCount: Int {
        routines.filter { $0.status == .active }.count
    }
}

public enum FleetStatusFilterOption: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all = "All"
    case running = "Running"
    case paused = "Paused"
    case attention = "Attention"

    public var id: String { rawValue }
}

public enum FleetControlLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(FleetControlSnapshot)
    case failed(String)
}
