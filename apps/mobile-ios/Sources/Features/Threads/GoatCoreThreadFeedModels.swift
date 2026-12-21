import Foundation

/// Turn item kinds the feed groups and folds (RN `OrchestrationV2TurnItem["type"]`, `apps/mobile/src/lib/threadActivity.ts`).
public enum ThreadFeedItemKind: String, Sendable, Equatable, Hashable, Codable {
    case reasoning
    case commandExecution
    case fileChange
    case fileSearch
    case webSearch
    case dynamicTool
    case subagent
    case approvalRequest
    case userInputRequest
    case error
    case notification
    case compaction
    case handoff
    case systemNotice
    case proposedPlan
    case threadCreated
    case fork
    case humanHandoff
    case secretRequest
    case runInterruptResult
    case other

    /// RN `itemIsToolLike` (`lib/threadActivity.ts:331-343`).
    public var isToolLike: Bool {
        switch self {
        case .reasoning, .commandExecution, .fileChange, .fileSearch, .webSearch, .approvalRequest,
             .userInputRequest, .dynamicTool, .subagent:
            return true
        default:
            return false
        }
    }
}

/// RN `WorkLogToolLifecycleStatus`.
public enum ThreadFeedLifecycle: String, Sendable, Equatable, Hashable, Codable {
    case inProgress
    case completed
    case failed
    case declined
    case stopped
    case idle
}

/// RN `ToolGroupAction` (`packages/goat2-client/src/work-log/presentation.ts:5-21`), the subset a mobile feed reports.
public enum ThreadFeedToolAction: String, Sendable, Equatable, Hashable, Codable {
    case read
    case list
    case edit
    case command
    case threadCreate
    case browser
    case device
    case codeSearch
    case search
    case other
    case update
}

public struct ThreadFeedLineCounts: Sendable, Equatable, Hashable, Codable {
    public let additions: Int
    public let deletions: Int

    public init(additions: Int, deletions: Int) {
        self.additions = additions
        self.deletions = deletions
    }
}

/// RN `OrchestrationV2Subagent.status` (the host's subagent status values).
public enum ThreadFeedSubagentStatus: String, Sendable, Equatable, Hashable, Codable {
    case pending
    case running
    case waiting
    case completed
    case failed
    case idle
    case cancelled
    case interrupted

    /// RN `isOrchestrationV2WorkActive`.
    public var isActive: Bool {
        self == .pending || self == .running || self == .waiting
    }

    /// The word a subagent row shows (RN `rowStatusLabel`, `features/threads/threadAgentsPresentation.ts:54-73`).
    public var label: String {
        switch self {
        case .pending, .running: "Working"
        case .waiting: "Waiting"
        case .idle: "Idle"
        case .completed: "Completed"
        case .failed: "Failed"
        case .cancelled: "Cancelled"
        case .interrupted: "Interrupted"
        }
    }
}

public struct ThreadFeedSubagent: Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let status: ThreadFeedSubagentStatus
    /// Worded from `status` on the phone, as RN words it; the host sends the status value only.
    public var statusLabel: String { status.label }
    public let providerTurnID: String?
    public let childThreadID: String?
    /// Provider of the agent, for its avatar glyph.
    public let providerID: String?
    public let modelLabel: String?
    public let detail: String?
    public let startedAt: Date?
    public let completedAt: Date?

    public init(
        id: String,
        title: String,
        status: ThreadFeedSubagentStatus,
        providerTurnID: String? = nil,
        childThreadID: String? = nil,
        providerID: String? = nil,
        modelLabel: String? = nil,
        detail: String? = nil,
        startedAt: Date? = nil,
        completedAt: Date? = nil
    ) {
        self.id = id
        self.title = title
        self.status = status
        self.providerTurnID = providerTurnID
        self.childThreadID = childThreadID
        self.providerID = providerID
        self.modelLabel = modelLabel
        self.detail = detail
        self.startedAt = startedAt
        self.completedAt = completedAt
    }
}

/// One turn item as the feed shows it (RN `ThreadFeedActivity`, `apps/mobile/src/lib/threadActivityTypes.ts:42-65`).
/// The host sends the item's structured fields; the phone words the row from them (`displayLabel`), as RN's `itemSummary`
/// does (`lib/threadActivity.ts:380-450`).
public struct ThreadFeedActivity: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let createdAt: Date
    public let runID: String?
    public let attemptID: String?
    public let kind: ThreadFeedItemKind
    public let lifecycle: ThreadFeedLifecycle
    public let action: ThreadFeedToolAction
    /// The item's own title from the host (RN `item.title`), empty when it has none. Rows show `displayLabel`.
    public let label: String
    /// A present-tense label the host sends while the item runs; rows word one from the fields when it is nil.
    public let liveLabel: String?
    /// The command a command item ran, or the call lines of a tool (arguments, search pattern).
    public let callText: String?
    /// Expanded output, reasoning text, or error message.
    public let detail: String?
    public let exitCode: Int?
    public let changedFiles: [String]
    /// A search item's query, file glob and target folder (RN `formatSearchToolLabel` input).
    public let searchQuery: String?
    public let searchGlob: String?
    public let searchTarget: String?
    public let lineCounts: ThreadFeedLineCounts?
    /// Unified diff a file change opens to.
    public let inlineDiff: String?
    /// RN `workEntryDisplayIndicatesToolFailure`.
    public let indicatesFailure: Bool
    /// RN `itemIsProminent` (fork, thread created, warning notice, plan, handoff, secret request, running screen cell).
    public let isProminentItem: Bool
    public let isUsageLimit: Bool
    public let questionAnswer: String?
    public let subagent: ThreadFeedSubagent?
    public let isStreaming: Bool
    public let deferredWork: Bool
    /// The child a delegate spawn started; RN drops the spawn row when that child shows as a subagent.
    public let delegatedChildID: String?
    /// A notification that names a child agent thread opens that thread on tap.
    public let notifiedChildThreadID: String?
    /// The artifact a completed tool saved (RN `turnArtifactCards.logic.ts:34-69` reads it from the tool output).
    public let savedArtifact: ThreadFeedArtifactRef?
    /// Inline child/launched thread cards projected from `thread_created` or GOAT `thread.launch` / `create_threads` / `task.create` / `thread.send` calls.
    public let turnThreadCards: [ThreadFeedTurnThreadCard]

    public init(
        id: String,
        createdAt: Date,
        runID: String?,
        attemptID: String? = nil,
        kind: ThreadFeedItemKind,
        lifecycle: ThreadFeedLifecycle,
        action: ThreadFeedToolAction = .other,
        label: String = "",
        liveLabel: String? = nil,
        callText: String? = nil,
        detail: String? = nil,
        exitCode: Int? = nil,
        changedFiles: [String] = [],
        searchQuery: String? = nil,
        searchGlob: String? = nil,
        searchTarget: String? = nil,
        lineCounts: ThreadFeedLineCounts? = nil,
        inlineDiff: String? = nil,
        indicatesFailure: Bool = false,
        isProminentItem: Bool = false,
        isUsageLimit: Bool = false,
        questionAnswer: String? = nil,
        subagent: ThreadFeedSubagent? = nil,
        isStreaming: Bool = false,
        deferredWork: Bool = false,
        delegatedChildID: String? = nil,
        notifiedChildThreadID: String? = nil,
        savedArtifact: ThreadFeedArtifactRef? = nil,
        turnThreadCards: [ThreadFeedTurnThreadCard] = []
    ) {
        self.id = id
        self.createdAt = createdAt
        self.runID = runID
        self.attemptID = attemptID
        self.kind = kind
        self.lifecycle = lifecycle
        self.action = action
        self.label = label
        self.liveLabel = liveLabel
        self.callText = callText
        self.detail = detail
        self.exitCode = exitCode
        self.changedFiles = changedFiles
        self.searchQuery = searchQuery
        self.searchGlob = searchGlob
        self.searchTarget = searchTarget
        self.lineCounts = lineCounts
        self.inlineDiff = inlineDiff
        self.indicatesFailure = indicatesFailure
        self.isProminentItem = isProminentItem
        self.isUsageLimit = isUsageLimit
        self.questionAnswer = questionAnswer
        self.subagent = subagent
        self.isStreaming = isStreaming
        self.deferredWork = deferredWork
        self.delegatedChildID = delegatedChildID
        self.notifiedChildThreadID = notifiedChildThreadID
        self.savedArtifact = savedArtifact
        self.turnThreadCards = turnThreadCards
    }

    /// A failed provider error (RN `item.type === "error" && item.status === "failed"`).
    public var isSevereProviderError: Bool {
        kind == .error && lifecycle == .failed
    }

    /// RN `prominent` (`lib/threadActivity.ts:596`).
    public var isProminent: Bool {
        isProminentItem || isSevereProviderError
    }

    /// RN `ThreadFeedActivity.status` (`lib/threadActivity.ts:357-367`, `:597-602`).
    public var outcome: ThreadFeedActivityOutcome? {
        if kind == .error {
            if lifecycle == .failed { return isUsageLimit ? .neutral : .failure }
            return lifecycle == .completed ? .success : .neutral
        }
        if indicatesFailure { return .failure }
        if kind == .notification { return nil }
        guard kind.isToolLike else { return nil }
        if lifecycle == .failed { return .failure }
        return lifecycle == .completed ? .success : .neutral
    }

    /// RN `canExpand` (`lib/threadActivity.ts:585-589`): failed provider errors never expand.
    public var canExpand: Bool {
        if isSevereProviderError || notifiedChildThreadID != nil { return false }
        return hasText(callText) || hasText(detail) || hasText(inlineDiff) || questionAnswer != nil || (exitCode ?? 0) != 0
    }

    /// RN `getCopyText` (`lib/threadActivity.ts:568-577`).
    public var copyText: String {
        var parts: [String] = []
        for part in [label, callText, detail] {
            guard let part, !part.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            if !parts.contains(part) { parts.append(part) }
        }
        return parts.joined(separator: "\n")
    }

    private func hasText(_ value: String?) -> Bool {
        guard let value else { return false }
        return !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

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

