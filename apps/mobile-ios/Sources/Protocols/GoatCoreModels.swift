import Foundation

/// Explicit errors surfaced across the `GoatCoreClientProtocol` boundary.
public enum GoatCoreError: Error, Sendable, Equatable, LocalizedError {
    /// M1-INT UniFFI / M2-A GoatMobileKit concrete bridge has not been attached to this build.
    case coreBindingNotAttached(operation: String)
    /// Host environment is currently unreachable or disconnected.
    case environmentOffline(environmentID: String)
    /// Host authentication token or pairing session expired and must be re-authenticated.
    case authExpired(environmentID: String)
    /// Pairing URI, QR payload, or manual pairing code failed validation.
    case invalidPairingInput(reason: String)
    /// Backend/RPC failure returned from Rust core.
    case rpcFailure(message: String)

    public var errorDescription: String? {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation). Link M1-INT UniFFI + M2-A GoatMobileKit to connect."
        case .environmentOffline(let environmentID):
            return "Machine \(environmentID) is offline."
        case .authExpired(let environmentID):
            return "Session for \(environmentID) expired. Re-pair or sign in again to reconnect."
        case .invalidPairingInput(let reason):
            return reason
        case .rpcFailure(let message):
            return message
        }
    }
}

public enum MachineConnectionStatus: String, Sendable, Equatable, Codable {
    case online
    case connecting
    case degraded
    case offline
    case authExpired
}

public enum ConnectionRouteKind: String, Sendable, Equatable, Codable {
    case directLAN = "Direct LAN"
    case tailscaleDirect = "Tailscale Direct"
    case penRelay = "Pen Relay"

    public var sfSymbol: String {
        switch self {
        case .directLAN:
            return "wifi"
        case .tailscaleDirect:
            return "network"
        case .penRelay:
            return "point.3.connected.trianglepath.dotted"
        }
    }

    public static func inferred(from transportLabel: String) -> ConnectionRouteKind {
        let lower = transportLabel.lowercased()
        if lower.contains("tailscale") {
            return .tailscaleDirect
        }
        if lower.contains("lan") || lower.contains("direct") {
            return .directLAN
        }
        return .penRelay
    }
}

public struct MachineSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let transportLabel: String
    public let routeKind: ConnectionRouteKind
    public let status: MachineConnectionStatus
    public let activeThreadCount: Int
    public let hostAddress: String
    public let latencyMillis: Int?

    public init(
        id: String,
        name: String,
        transportLabel: String,
        status: MachineConnectionStatus,
        activeThreadCount: Int,
        routeKind: ConnectionRouteKind? = nil,
        hostAddress: String = "",
        latencyMillis: Int? = nil
    ) {
        self.id = id
        self.name = name
        self.transportLabel = transportLabel
        self.routeKind = routeKind ?? ConnectionRouteKind.inferred(from: transportLabel)
        self.status = status
        self.activeThreadCount = activeThreadCount
        self.hostAddress = hostAddress
        self.latencyMillis = latencyMillis
    }
}

public enum BotActivityState: String, Sendable, Equatable, Codable {
    case working
    case needsAttention
    case idle
    case offline
}

public struct BotScheduleSummary: Sendable, Equatable, Hashable {
    public let cadenceLabel: String
    public let nextRunLabel: String
    public let isEnabled: Bool
    public let lastOutcomeLabel: String

    public init(
        cadenceLabel: String,
        nextRunLabel: String,
        isEnabled: Bool,
        lastOutcomeLabel: String
    ) {
        self.cadenceLabel = cadenceLabel
        self.nextRunLabel = nextRunLabel
        self.isEnabled = isEnabled
        self.lastOutcomeLabel = lastOutcomeLabel
    }
}

public struct BotRosterItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let roleSummary: String
    public let machineName: String
    public let activityState: BotActivityState
    public let needsYou: Bool
    public let unreadCount: Int
    public let activeThreadID: String?
    public let isOwnedAgent: Bool
    public let defaultModelLabel: String
    public let scheduleSummary: BotScheduleSummary?

    public init(
        id: String,
        name: String,
        roleSummary: String,
        machineName: String,
        activityState: BotActivityState,
        needsYou: Bool,
        unreadCount: Int,
        activeThreadID: String?,
        isOwnedAgent: Bool = true,
        defaultModelLabel: String = "Default",
        scheduleSummary: BotScheduleSummary? = nil
    ) {
        self.id = id
        self.name = name
        self.roleSummary = roleSummary
        self.machineName = machineName
        self.activityState = activityState
        self.needsYou = needsYou
        self.unreadCount = unreadCount
        self.activeThreadID = activeThreadID
        self.isOwnedAgent = isOwnedAgent
        self.defaultModelLabel = defaultModelLabel
        self.scheduleSummary = scheduleSummary
    }
}

public enum ThreadRunState: String, Sendable, Equatable, Codable {
    case running
    case needsApproval
    case idle
    case failed
}

public struct ThreadSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let projectName: String
    public let machineID: String
    public let machineName: String
    public let previewText: String
    public let updatedRelativeLabel: String
    public let runState: ThreadRunState
    public let unreadCount: Int
    public let isPinned: Bool
    public let isArchived: Bool
    public let isOwnedAgent: Bool

    public init(
        id: String,
        title: String,
        projectName: String,
        machineName: String,
        previewText: String,
        updatedRelativeLabel: String,
        runState: ThreadRunState,
        unreadCount: Int,
        isPinned: Bool,
        isArchived: Bool = false,
        isOwnedAgent: Bool = true,
        machineID: String = ""
    ) {
        self.id = id
        self.title = title
        self.projectName = projectName
        self.machineID = machineID.isEmpty ? machineName : machineID
        self.machineName = machineName
        self.previewText = previewText
        self.updatedRelativeLabel = updatedRelativeLabel
        self.runState = runState
        self.unreadCount = unreadCount
        self.isPinned = isPinned
        self.isArchived = isArchived
        self.isOwnedAgent = isOwnedAgent
    }
}

public enum InboxPriorityBucket: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case needsYou = "Needs You"
    case running = "Running"
    case unreadDone = "Unread Done"
    case snoozed = "Snoozed"

    public var id: String { rawValue }
}

public enum InboxDecisionKind: String, Sendable, Equatable, Codable {
    case approval
    case question
    case pullRequestReview
    case runFailure
    case runningUpdate
    case completedResult
}

public struct InboxDecisionItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let kind: InboxDecisionKind
    public let bucket: InboxPriorityBucket
    public let title: String
    public let summary: String
    public let sourceLabel: String
    public let ageLabel: String
    public let requiresBiometricApproval: Bool
    public let isUnread: Bool
    public let snoozeUntilLabel: String?
    public let questionPrompt: String?
    public let quickAnswerOptions: [String]

    public init(
        id: String,
        threadID: String,
        kind: InboxDecisionKind,
        title: String,
        summary: String,
        sourceLabel: String,
        ageLabel: String,
        requiresBiometricApproval: Bool,
        bucket: InboxPriorityBucket = .needsYou,
        isUnread: Bool = true,
        snoozeUntilLabel: String? = nil,
        questionPrompt: String? = nil,
        quickAnswerOptions: [String] = []
    ) {
        self.id = id
        self.threadID = threadID
        self.kind = kind
        self.bucket = bucket
        self.title = title
        self.summary = summary
        self.sourceLabel = sourceLabel
        self.ageLabel = ageLabel
        self.requiresBiometricApproval = requiresBiometricApproval
        self.isUnread = isUnread
        self.snoozeUntilLabel = snoozeUntilLabel
        self.questionPrompt = questionPrompt
        self.quickAnswerOptions = quickAnswerOptions
    }
}

public enum InboxDecisionAction: String, Sendable, Equatable {
    case approve
    case deny
}

public struct LibrarySectionSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String
    public let itemCount: Int

    public init(
        id: String,
        title: String,
        subtitle: String,
        sfSymbol: String,
        itemCount: Int
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
        self.itemCount = itemCount
    }
}

public struct WorkspaceSnapshot: Sendable, Equatable {
    public let accountInitials: String
    public let activeMachine: MachineSummary?
    public let machines: [MachineSummary]
    public let bots: [BotRosterItem]
    public let threads: [ThreadSummary]
    public let inboxItems: [InboxDecisionItem]
    public let librarySections: [LibrarySectionSummary]
    public let hasMoreThreads: Bool
    public let nextThreadsCursor: String?

    /// Tab badge count synced strictly to `Needs You` priority bucket.
    public var needsYouCount: Int {
        inboxItems.filter { $0.bucket == .needsYou }.count
    }

    public init(
        accountInitials: String,
        activeMachine: MachineSummary?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        threads: [ThreadSummary],
        inboxItems: [InboxDecisionItem],
        librarySections: [LibrarySectionSummary],
        hasMoreThreads: Bool = false,
        nextThreadsCursor: String? = nil
    ) {
        self.accountInitials = accountInitials
        self.activeMachine = activeMachine
        self.machines = machines
        self.bots = bots
        self.threads = threads
        self.inboxItems = inboxItems
        self.librarySections = librarySections
        self.hasMoreThreads = hasMoreThreads
        self.nextThreadsCursor = nextThreadsCursor
    }
}

public enum PairingMethodInput: Sendable, Equatable {
    case qrPayload(String)
    case pairingURI(String)
    case manualCode(String)
}

/// Render contract preferences for M2-A `GoatThreadFeedCore` (`UICollectionView` streaming cells).
public struct ThreadFeedRenderContract: Sendable, Equatable {
    public let prefersReconfigureItems: Bool
    public let usesDisplayLinkFrameBatching: Bool
    public let usesBottomAnchorWithoutScaleInversion: Bool

    public static let nativeDefault = ThreadFeedRenderContract(
        prefersReconfigureItems: true,
        usesDisplayLinkFrameBatching: true,
        usesBottomAnchorWithoutScaleInversion: true
    )
}
