import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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
        case .pending, .running: GoatL10n.sourceText("Working")
        case .waiting: GoatL10n.sourceText("Waiting")
        case .idle: GoatL10n.sourceText("Idle")
        case .completed: GoatL10n.sourceText("Completed")
        case .failed: GoatL10n.sourceText("Failed")
        case .cancelled: GoatL10n.sourceText("Cancelled")
        case .interrupted: GoatL10n.sourceText("Interrupted")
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
    /// Set when this agent is a workflow run.
    var workflow: FfiWorkflowRunView?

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
    /// True when the host withheld the file-change patch from `read_page` and expects lazy `get_turn_item`.
    public let patchOmitted: Bool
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
    /// True when `command_execution` or `dynamic_tool` output was omitted from `read_page` and needs lazy `get_turn_item`.
    public let outputOmitted: Bool
    /// True when `dynamic_tool` `input` was summarized (`{ truncated: true, summary: ... }`) and needs lazy `get_turn_item`.
    public let inputSummarized: Bool
    /// True when a finished `dynamic_tool` sent its output inline and it holds images, which only `get_turn_item` can draw.
    let outputNamesImages: Bool
    /// Structured results parsed from `web_search` or `file_search` `item["results"]`.
    public let searchResults: [ThreadFeedSearchResult]
    /// Structured ScreenCell / CUA presentation data (screenshots, receipts, errors, inline summary).
    public let screenCell: ThreadScreenCellData?
    /// Target machine metadata parsed from `thread_created.targetMachine` (`nodeId` + `name`) or `targetPeerNodeId`.
    public let targetMachineNodeID: String?
    public let targetMachineName: String?
    /// Inline child/launched thread cards projected from `thread_created` or GOAT `thread.launch` / `create_threads` / `task.create` / `thread.send` calls.
    public let turnThreadCards: [ThreadFeedTurnThreadCard]
    /// The steps of a `todo_list` item, for `ThreadTasksProgressBannerView`.
    public let taskList: ThreadFeedTaskList?
    /// Provider-reported auto-review outcome (`nativeItemRef.autoReview`); nil when absent (silent default).
    public var autoReview: ThreadAutoReviewDecision?
    /// What single kinds of rows need on top.
    public var extras: ThreadFeedActivityExtras?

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
        patchOmitted: Bool = false,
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
        outputOmitted: Bool = false,
        inputSummarized: Bool = false,
        searchResults: [ThreadFeedSearchResult] = [],
        screenCell: ThreadScreenCellData? = nil,
        targetMachineNodeID: String? = nil,
        targetMachineName: String? = nil,
        turnThreadCards: [ThreadFeedTurnThreadCard] = [],
        taskList: ThreadFeedTaskList? = nil,
        autoReview: ThreadAutoReviewDecision? = nil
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
        self.patchOmitted = patchOmitted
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
        self.outputOmitted = outputOmitted
        self.inputSummarized = inputSummarized
        self.outputNamesImages = kind == .dynamicTool && lifecycle != .inProgress && ThreadWorkItemDetailParser.outputNamesImages(detail)
        self.searchResults = searchResults
        self.screenCell = screenCell
        self.targetMachineNodeID = targetMachineNodeID
        self.targetMachineName = targetMachineName
        self.turnThreadCards = turnThreadCards
        self.taskList = taskList
        self.autoReview = autoReview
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

    /// RN `turnItemNeedsDetailFetch` (`packages/client-runtime/src/work-log/itemDetail.ts:237-246`).
    public var needsLazyDetailFetch: Bool {
        if kind == .commandExecution { return outputOmitted }
        if kind == .dynamicTool { return outputOmitted || inputSummarized || outputNamesImages }
        return false
    }

    /// RN `canExpand` (`lib/threadActivity.ts:585-589`, `itemDetail.ts:360-382`): failed provider errors never expand.
    public var canExpand: Bool {
        if isSevereProviderError || notifiedChildThreadID != nil { return false }
        if kind == .fileChange && lifecycle != .failed && patchOmitted { return true }
        if outputOmitted || inputSummarized { return true }
        if !searchResults.isEmpty || extras?.codeCalls != nil || taskList != nil { return true }
        if let screenCell, screenCell.canExpand { return true }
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
