import Foundation

/// Explicit errors surfaced across the `GoatCoreClientProtocol` boundary.
public enum GoatCoreError: Error, Sendable, Equatable, LocalizedError {
    /// M1-INT UniFFI / M2-A GoatMobileKit concrete bridge has not been attached to this build.
    case coreBindingNotAttached(operation: String)
    /// Host environment is currently unreachable or disconnected.
    case environmentOffline(environmentID: String)
    /// Pairing URI or manual pairing code failed validation.
    case invalidPairingInput(reason: String)
    /// Backend/RPC failure returned from Rust core.
    case rpcFailure(message: String)

    public var errorDescription: String? {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation). Link M1-INT UniFFI + M2-A GoatMobileKit to connect."
        case .environmentOffline(let environmentID):
            return "Machine \(environmentID) is offline."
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
}

public struct MachineSummary: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let transportLabel: String
    public let status: MachineConnectionStatus
    public let activeThreadCount: Int

    public init(
        id: String,
        name: String,
        transportLabel: String,
        status: MachineConnectionStatus,
        activeThreadCount: Int
    ) {
        self.id = id
        self.name = name
        self.transportLabel = transportLabel
        self.status = status
        self.activeThreadCount = activeThreadCount
    }
}

public enum BotActivityState: String, Sendable, Equatable, Codable {
    case working
    case needsAttention
    case idle
    case offline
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

    public init(
        id: String,
        name: String,
        roleSummary: String,
        machineName: String,
        activityState: BotActivityState,
        needsYou: Bool,
        unreadCount: Int,
        activeThreadID: String?
    ) {
        self.id = id
        self.name = name
        self.roleSummary = roleSummary
        self.machineName = machineName
        self.activityState = activityState
        self.needsYou = needsYou
        self.unreadCount = unreadCount
        self.activeThreadID = activeThreadID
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
    public let machineName: String
    public let previewText: String
    public let updatedRelativeLabel: String
    public let runState: ThreadRunState
    public let unreadCount: Int
    public let isPinned: Bool

    public init(
        id: String,
        title: String,
        projectName: String,
        machineName: String,
        previewText: String,
        updatedRelativeLabel: String,
        runState: ThreadRunState,
        unreadCount: Int,
        isPinned: Bool
    ) {
        self.id = id
        self.title = title
        self.projectName = projectName
        self.machineName = machineName
        self.previewText = previewText
        self.updatedRelativeLabel = updatedRelativeLabel
        self.runState = runState
        self.unreadCount = unreadCount
        self.isPinned = isPinned
    }
}

public enum InboxDecisionKind: String, Sendable, Equatable, Codable {
    case approval
    case question
    case pullRequestReview
}

public struct InboxDecisionItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let kind: InboxDecisionKind
    public let title: String
    public let summary: String
    public let sourceLabel: String
    public let ageLabel: String
    public let requiresBiometricApproval: Bool

    public init(
        id: String,
        threadID: String,
        kind: InboxDecisionKind,
        title: String,
        summary: String,
        sourceLabel: String,
        ageLabel: String,
        requiresBiometricApproval: Bool
    ) {
        self.id = id
        self.threadID = threadID
        self.kind = kind
        self.title = title
        self.summary = summary
        self.sourceLabel = sourceLabel
        self.ageLabel = ageLabel
        self.requiresBiometricApproval = requiresBiometricApproval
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

public enum ThreadMessageRole: String, Sendable, Equatable, Codable {
    case user
    case assistant
    case tool
}

public struct ThreadMessageItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let role: ThreadMessageRole
    public let authorLabel: String
    public let body: String
    public let timestampLabel: String
    public let isStreaming: Bool

    public init(
        id: String,
        role: ThreadMessageRole,
        authorLabel: String,
        body: String,
        timestampLabel: String,
        isStreaming: Bool
    ) {
        self.id = id
        self.role = role
        self.authorLabel = authorLabel
        self.body = body
        self.timestampLabel = timestampLabel
        self.isStreaming = isStreaming
    }
}

public struct ThreadDetailSnapshot: Sendable, Equatable {
    public let summary: ThreadSummary
    public let messages: [ThreadMessageItem]
    public let activeModelLabel: String

    public init(
        summary: ThreadSummary,
        messages: [ThreadMessageItem],
        activeModelLabel: String
    ) {
        self.summary = summary
        self.messages = messages
        self.activeModelLabel = activeModelLabel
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

    public var needsYouCount: Int {
        inboxItems.count
    }

    public init(
        accountInitials: String,
        activeMachine: MachineSummary?,
        machines: [MachineSummary],
        bots: [BotRosterItem],
        threads: [ThreadSummary],
        inboxItems: [InboxDecisionItem],
        librarySections: [LibrarySectionSummary]
    ) {
        self.accountInitials = accountInitials
        self.activeMachine = activeMachine
        self.machines = machines
        self.bots = bots
        self.threads = threads
        self.inboxItems = inboxItems
        self.librarySections = librarySections
    }
}

public enum PairingMethodInput: Sendable, Equatable {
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
