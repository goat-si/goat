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

public enum InboxDecisionKind: String, Sendable, Equatable, Codable {
    /// RN `DecisionItem` kinds (`apps/mobile/src/features/workspace/InboxTabScreen.tsx`).
    case approval
    case userInput
    case decision
    case handoff
    case secret
}

public struct InboxDecisionItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let kind: InboxDecisionKind
    public let title: String
    public let summary: String
    public let sourceLabel: String
    public let ageLabel: String
    /// Read by `WorkspaceViewModel.resolveDecision`. The Inbox tab does not prompt for it.
    public let requiresBiometricApproval: Bool
    /// RN `threadMachineKey`. Nil falls back to the source-label machine resolver.
    public let machineID: String?
    public let threadTitle: String?
    /// RN `routing.routedTo == "parent"`.
    public let routedToParent: Bool
    public let parentTitle: String?
    public let escalation: InboxEscalation?
    public let approval: InboxApprovalRequest?
    public let questions: [InboxQuestion]
    public let decision: InboxDurableDecision?
    public let handoff: InboxHandoffRequest?
    public let secret: InboxSecretRequest?
    /// RN `canOperateItem`: this connection may answer the request (InboxTabScreen.tsx:1307-1309).
    public let canOperate: Bool
    /// RN `isItemPaused`: the request is being re-checked before it can be answered (InboxTabScreen.tsx:1306).
    public let isPaused: Bool

    public init(
        id: String,
        threadID: String,
        kind: InboxDecisionKind,
        title: String,
        summary: String,
        sourceLabel: String,
        ageLabel: String,
        requiresBiometricApproval: Bool,
        machineID: String? = nil,
        threadTitle: String? = nil,
        routedToParent: Bool = false,
        parentTitle: String? = nil,
        escalation: InboxEscalation? = nil,
        approval: InboxApprovalRequest? = nil,
        questions: [InboxQuestion] = [],
        decision: InboxDurableDecision? = nil,
        handoff: InboxHandoffRequest? = nil,
        secret: InboxSecretRequest? = nil,
        canOperate: Bool = true,
        isPaused: Bool = false
    ) {
        self.id = id
        self.threadID = threadID
        self.kind = kind
        self.title = title
        self.summary = summary
        self.sourceLabel = sourceLabel
        self.ageLabel = ageLabel
        self.requiresBiometricApproval = requiresBiometricApproval
        self.machineID = machineID
        self.threadTitle = threadTitle
        self.routedToParent = routedToParent
        self.parentTitle = parentTitle
        self.escalation = escalation
        self.approval = approval
        self.questions = questions
        self.decision = decision
        self.handoff = handoff
        self.secret = secret
        self.canOperate = canOperate
        self.isPaused = isPaused
    }
}

public enum InboxDecisionAction: String, Sendable, Equatable {
    case approve
    /// RN "Allow session" (`ProviderApprovalDecision` `acceptForSession`, `PendingApprovalCard.tsx:48-52`).
    case approveForSession
    /// RN `acceptAlways`, a choice some providers offer (`packages/contracts/src/providerPolicy.ts:50-56`).
    case approveAlways
    case deny
    /// RN `cancel` ("Cancel", "Not now"): closes the request without declining it (`providerPolicy.ts:50-56`, `:117-121`).
    case cancel

    /// True for the choices that let the request go ahead.
    public var isApproval: Bool {
        switch self {
        case .approve, .approveForSession, .approveAlways: return true
        case .deny, .cancel: return false
        }
    }

    /// The `decision` the host's `runtime-request.respond` command carries for this choice
    /// (RN `respondToThreadApproval`, `packages/client-runtime/src/operations/commands.ts:927-938`).
    public var providerDecision: ThreadApprovalDecision {
        switch self {
        case .approve: return .accept
        case .approveForSession: return .acceptForSession
        case .approveAlways: return .acceptAlways
        case .deny: return .decline
        case .cancel: return .cancel
        }
    }

    /// The closed line a resolved request shows.
    public var resolutionLabel: String {
        switch self {
        case .approve, .approveForSession, .approveAlways: return "Approved"
        case .deny: return "Denied"
        case .cancel: return "Cancelled"
        }
    }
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

    /// Header capsule and dock dot. RN person-routed queue (`inboxBadge.ts` waiting count).
    public var needsYouCount: Int {
        inboxItems.filter { !$0.routedToParent }.count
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
