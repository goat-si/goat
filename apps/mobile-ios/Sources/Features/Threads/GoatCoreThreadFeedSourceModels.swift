import Foundation

public enum ThreadFeedActivityOutcome: String, Sendable, Equatable, Hashable {
    case success
    case failure
    case neutral
}

public enum ThreadFeedInputIntent: String, Sendable, Equatable, Hashable, Codable {
    case normal
    case steer
}

/// The provider's phase for an assistant reply (RN `assistant_message.phase`); nil when the engine sends none.
public enum ThreadFeedAnswerPhase: String, Sendable, Equatable, Hashable, Codable {
    case finalAnswer
    case commentary
}

/// RN `ProviderApprovalDecision`.
public enum ThreadApprovalDecision: String, Sendable, Equatable, Hashable, Codable {
    case accept
    case acceptForSession
    case acceptAlways
    case decline
    case cancel

    /// The native decision call this choice sends; each provider decision keeps its own value.
    public var action: InboxDecisionAction {
        switch self {
        case .accept: return .approve
        case .acceptForSession: return .approveForSession
        case .acceptAlways: return .approveAlways
        case .decline: return .deny
        case .cancel: return .cancel
        }
    }
}

/// One choice a provider offers on an approval (RN `ProviderApprovalOption`).
public struct ThreadApprovalOption: Sendable, Equatable, Hashable {
    public let decision: ThreadApprovalDecision
    public let label: String
    public let warning: String?

    public init(decision: ThreadApprovalDecision, label: String, warning: String? = nil) {
        self.decision = decision
        self.label = label
        self.warning = warning
    }
}

/// Files a turn changed, for its +N −N stat (RN `ThreadCheckpointSummary`).
public struct ThreadFeedCheckpoint: Sendable, Equatable, Hashable {
    public let runID: String
    public let fileCount: Int
    public let additions: Int
    public let deletions: Int
    /// RN `checkpointTurnCount`: the turn the review opens at (`turn:<count>`); nil when the host sent none.
    public let turnCount: Int?

    public init(runID: String, fileCount: Int, additions: Int, deletions: Int, turnCount: Int? = nil) {
        self.runID = runID
        self.fileCount = fileCount
        self.additions = additions
        self.deletions = deletions
        self.turnCount = turnCount
    }
}

public struct ThreadFeedMessage: Identifiable, Sendable, Equatable, Hashable {
    public let item: ThreadMessageItem
    public let runID: String?
    public let intent: ThreadFeedInputIntent
    public let phase: ThreadFeedAnswerPhase?
    public let createdAt: Date
    public let updatedAt: Date
    public let checkpoint: ThreadFeedCheckpoint?
    /// Artifacts the turn saved, shown as chips under its last reply (RN `TurnArtifactCards`).
    public let artifacts: [ThreadFeedArtifactRef]
    /// Files and images the message carries; a message with no text and none of these is not shown.
    public let attachmentCount: Int

    public var id: String { item.id }

    public init(
        item: ThreadMessageItem,
        runID: String?,
        intent: ThreadFeedInputIntent = .normal,
        phase: ThreadFeedAnswerPhase? = nil,
        createdAt: Date,
        updatedAt: Date? = nil,
        checkpoint: ThreadFeedCheckpoint? = nil,
        artifacts: [ThreadFeedArtifactRef] = [],
        attachmentCount: Int = 0
    ) {
        self.item = item
        self.runID = runID
        self.intent = intent
        self.phase = phase
        self.createdAt = createdAt
        self.updatedAt = updatedAt ?? createdAt
        self.checkpoint = checkpoint
        self.artifacts = artifacts
        self.attachmentCount = attachmentCount
    }
}

/// A saved artifact a turn produced; `artifactID` is nil until the kept tool output names it.
public struct ThreadFeedArtifactRef: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let artifactID: String?
    public let title: String
    public let version: Int?
    public let pendingSourceItemID: String?

    public init(id: String, artifactID: String?, title: String, version: Int? = nil, pendingSourceItemID: String? = nil) {
        self.id = id
        self.artifactID = artifactID
        self.title = title
        self.version = version
        self.pendingSourceItemID = pendingSourceItemID
    }
}

/// A feed entry that is neither a message nor work (RN `ThreadFeedEntry` `html-render`, `sent-message`, `mcp-app`,
/// `lib/threadActivityTypes.ts:115-140`). A folded turn never hides one (`lib/threadActivity.ts:900-905`).
public struct ThreadFeedRetainedItem: Identifiable, Sendable, Equatable, Hashable {
    public enum Content: Sendable, Equatable, Hashable {
        /// An `html.render` result the host serves as an attachment (RN `HtmlRenderReference`).
        case htmlRender(attachmentID: String, title: String, height: Double?)
        /// A message the agent sent on, shown as assistant markdown.
        case sentMessage(text: String)
        /// An MCP app view the host serves as an attachment.
        case mcpApp(attachmentID: String, title: String, reference: GoatMcpAppReference? = nil)
        /// A generated image or video (RN `MobileMediaGenCard`).
        case mediaGen(ThreadMediaGenCardModel)
    }

    public let id: String
    public let createdAt: Date
    public let runID: String?
    public let content: Content

    public init(id: String, createdAt: Date, runID: String?, content: Content) {
        self.id = id
        self.createdAt = createdAt
        self.runID = runID
        self.content = content
    }
}

public enum ThreadFeedSourceEntry: Identifiable, Sendable, Equatable, Hashable {
    case message(ThreadFeedMessage)
    case activity(ThreadFeedActivity)
    case item(ThreadFeedRetainedItem)

    public var id: String {
        switch self {
        case .message(let message): return message.id
        case .activity(let activity): return activity.id
        case .item(let item): return item.id
        }
    }
}

/// RN `OrchestrationV2RunStatus`.
public enum ThreadFeedRunStatus: String, Sendable, Equatable, Hashable, Codable {
    case queued
    case preparing
    case starting
    case running
    case waiting
    case completed
    case failed
    case interrupted
    case cancelled
}

/// RN `ThreadFeedLatestRun` (`lib/threadActivityTypes.ts:197-204`).
public struct ThreadFeedRun: Sendable, Equatable, Hashable {
    public let runID: String
    public let status: ThreadFeedRunStatus
    public let startedAt: Date?
    public let completedAt: Date?
    public let turnEnded: Bool

    public init(
        runID: String,
        status: ThreadFeedRunStatus,
        startedAt: Date? = nil,
        completedAt: Date? = nil,
        turnEnded: Bool = false
    ) {
        self.runID = runID
        self.status = status
        self.startedAt = startedAt
        self.completedAt = completedAt
        self.turnEnded = turnEnded
    }

    /// RN `threadFeedRunIsUnsettled` (`lib/threadActivity.ts:638-649`).
    public var isUnsettled: Bool {
        if status == .queued { return false }
        return completedAt == nil || status == .preparing || status == .starting || status == .running
            || status == .waiting
    }
}

/// The ordered turn items and run state a thread's feed is built from.
public struct ThreadFeedSource: Sendable, Equatable {
    public let entries: [ThreadFeedSourceEntry]
    public let latestRun: ThreadFeedRun?
    public let activeWorkStartedAt: Date?
    public let runlessWorkActive: Bool

    public init(
        entries: [ThreadFeedSourceEntry],
        latestRun: ThreadFeedRun? = nil,
        activeWorkStartedAt: Date? = nil,
        runlessWorkActive: Bool = false
    ) {
        self.entries = entries
        self.latestRun = latestRun
        self.activeWorkStartedAt = activeWorkStartedAt
        self.runlessWorkActive = runlessWorkActive
    }
}

// MARK: - Search Results, ScreenCell, & Lazy Turn Item Detail Models (Build 19)
