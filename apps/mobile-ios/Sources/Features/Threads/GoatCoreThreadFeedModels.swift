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
    /// Threads launched or messaged by this activity (`thread_created` or GOAT thread/task tool calls) for `TurnThreadCardsView`.
    public let turnThreadTargets: [ThreadFeedTurnThreadTarget]
    /// Inline child/launched thread cards projected from `thread_created` or GOAT `thread.launch` / `create_threads` / `task.create` / `thread.send` calls.
    public let turnThreadCards: [ThreadFeedTurnThreadCard]
    /// The steps of a `todo_list` item, for `ThreadTasksProgressBannerView`.
    public let taskList: ThreadFeedTaskList?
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
        turnThreadTargets: [ThreadFeedTurnThreadTarget] = [],
        turnThreadCards: [ThreadFeedTurnThreadCard] = [],
        taskList: ThreadFeedTaskList? = nil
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
        self.turnThreadTargets = turnThreadTargets
        self.turnThreadCards = turnThreadCards
        self.taskList = taskList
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
        if !searchResults.isEmpty || extras?.codeCalls != nil { return true }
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

/// One `web_search` or `file_search` result parsed from `item["results"]` (RN `itemDetail.ts:288-339`).
public enum ThreadFeedSearchResult: Sendable, Equatable, Hashable {
    case file(fileName: String, line: Int?, column: Int?, preview: String?)
    case web(title: String?, url: String?, snippet: String?)
}

public enum ThreadScreenCellStatus: String, Sendable, Equatable, Hashable {
    case running, completed, failed, blocked, cancelled
}

public enum ThreadScreenCellTargetKind: String, Sendable, Equatable, Hashable {
    case browser, desktop, site, app, phone
}

public struct ThreadScreenCellImage: Sendable, Equatable, Hashable {
    public let attachmentID: String
    public let mimeType: String
    public let width: Int
    public let height: Int
    public let byteLen: Int?

    public init(attachmentID: String, mimeType: String = "image/png", width: Int = 1280, height: Int = 800, byteLen: Int? = nil) {
        self.attachmentID = attachmentID
        self.mimeType = mimeType
        self.width = max(1, width)
        self.height = max(1, height)
        self.byteLen = byteLen
    }
}

public struct ThreadScreenCellReceipt: Sendable, Equatable, Hashable {
    public let action: String
    public let target: String?
    public let status: String?
    public let detail: String?

    public init(action: String, target: String? = nil, status: String? = nil, detail: String? = nil) {
        self.action = action
        self.target = target
        self.status = status
        self.detail = detail
    }
}

/// Structured ScreenCell / CUA metadata matching RN `ScreenCellTimelineModel` (`screenCellPresentation.ts`).
public struct ThreadScreenCellData: Sendable, Equatable, Hashable {
    public let title: String
    public let usesActionFallbackTitle: Bool
    public let targetLabel: String?
    public let targetKind: ThreadScreenCellTargetKind?
    public let activityLabel: String?
    public let actionCount: Int?
    public let action: String
    public let status: ThreadScreenCellStatus
    public let durationMs: Int?
    public let durationLabel: String?
    public let images: [ThreadScreenCellImage]
    public let receipts: [ThreadScreenCellReceipt]
    public let diagnosticNote: String?
    public let engineLabel: String?
    public let engineReason: String?
    /// SHA-256 of the target's cached icon on the host (`ScreenTargetLabel.iconHash`), drawn by `WorkLogSurfaceIconView`.
    public let iconHash: String?

    public init(
        title: String, usesActionFallbackTitle: Bool = false, targetLabel: String? = nil,
        targetKind: ThreadScreenCellTargetKind? = nil, activityLabel: String? = nil, actionCount: Int? = nil,
        action: String = "run", status: ThreadScreenCellStatus = .completed, durationMs: Int? = nil,
        durationLabel: String? = nil, images: [ThreadScreenCellImage] = [], receipts: [ThreadScreenCellReceipt] = [],
        diagnosticNote: String? = nil, engineLabel: String? = nil, engineReason: String? = nil, iconHash: String? = nil
    ) {
        self.title = title; self.usesActionFallbackTitle = usesActionFallbackTitle
        self.targetLabel = targetLabel; self.targetKind = targetKind; self.activityLabel = activityLabel
        self.actionCount = actionCount; self.action = action; self.status = status
        self.durationMs = durationMs; self.durationLabel = durationLabel; self.images = images
        self.receipts = receipts; self.diagnosticNote = diagnosticNote
        self.engineLabel = engineLabel; self.engineReason = engineReason; self.iconHash = iconHash
    }

    public var canExpand: Bool {
        !images.isEmpty || !receipts.isEmpty || diagnosticNote != nil || engineReason != nil
    }

    /// RN `formatScreenCellInlineRow` (`screenCellPresentation.ts:680-715`).
    public var inlinePrimary: String {
        if let targetLabel, let activityLabel { return "\(targetLabel) · \(activityLabel)" }
        if let targetLabel {
            return (usesActionFallbackTitle || title == targetLabel) ? targetLabel : "\(targetLabel) · \(title)"
        }
        return activityLabel ?? title
    }

    public var inlineMeta: String? {
        var parts: [String] = []
        if let count = actionCount, count > 0 { parts.append(count == 1 ? "1 action" : "\(count) actions") }
        let hideSubsecondRunning = status == .running && (durationMs ?? 0) < 1000
        if !hideSubsecondRunning, let durationLabel { parts.append(Self.compactDuration(durationLabel)) }
        switch status {
        case .failed: parts.append("Failed")
        case .blocked: parts.append("Blocked")
        case .cancelled: parts.append("Cancelled")
        case .running, .completed: break
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// RN `compactDurationLabel` (`screenCellText.ts:264-270`): removes space before trailing `ms`/`s` only when single-unit (`"420 ms"` -> `"420ms"`, `"2.4 s"` -> `"2.4s"`, keeping `"2m 5s"` intact).
    private static func compactDuration(_ text: String) -> String {
        guard !text.contains("m ") else { return text }
        if text.hasSuffix(" ms") { return String(text.dropLast(3)) + "ms" }
        if text.hasSuffix(" s") { return String(text.dropLast(2)) + "s" }
        return text
    }
}

/// RN-parity secret, metacopy, stack-frame, JSON-dump, and hostname sanitizer (`screenCellText.ts` & `screenCellPresentation.ts`).
public enum ThreadScreenCellSanitizer {
    private static let metaTokens = [
        "screen_run", "goat_screen_run", "mcp__goat__goat_screen_run",
        "screen_cell", "dynamic_tool", "cua-driver", "cua_driver", "turn_item", "tool_call", "structuredcontent",
    ]
    private static let secretPatterns: [String] = [
        #"(?i)\b(?:password|passwd|secret|token|api[_-]key|authorization|typed[_-]text|auth[_-]token|pty[_-]auth[_-]token|trace[_-]auth[_-]token)\s*[:=]\s*\S"#,
        #"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{8,}"#,
        #"\bsk-[A-Za-z0-9_-]{10,}\b"#,
        #"\bghp_[A-Za-z0-9]{10,}\b"#,
        #"\bxox[baprs]-[A-Za-z0-9-]{10,}\b"#,
        #"(?i)\bakia[A-Za-z0-9]{12,}\b"#,
        #"(?i)\beyj[A-Za-z0-9_-]{12,}\.[A-Za-z0-9_-]{8,}\b"#,
    ]
    private static let stackFramePattern = #"\s+at\s+(?:[A-Za-z0-9_$.<>]+\s+\(|/|[A-Za-z]:\\).*$"#
    private static let truncatedJSONPattern = #"^\{\s*"[^"]+"\s*:"#

    public static func hasSecretValue(_ text: String) -> Bool {
        secretPatterns.contains { text.range(of: $0, options: .regularExpression) != nil }
    }

    public static func looksLikeJSONDump(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return (t.hasPrefix("{") && t.hasSuffix("}"))
            || (t.hasPrefix("[") && t.hasSuffix("]"))
            || t.range(of: truncatedJSONPattern, options: .regularExpression) != nil
    }

    public static func removeStackFrame(_ text: String) -> String {
        text.replacingOccurrences(of: stackFramePattern, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func extractSafeHostname(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty, trimmed.count <= 2048, !hasSecretValue(trimmed),
              let comps = URLComponents(string: trimmed),
              let scheme = comps.scheme?.lowercased(), scheme == "http" || scheme == "https",
              (comps.user ?? "").isEmpty, (comps.password ?? "").isEmpty,
              let host = comps.host?.trimmingCharacters(in: .whitespacesAndNewlines),
              !host.isEmpty, host.count <= 120 else { return nil }
        return host
    }

    public static func sanitizeText(_ raw: String?, maxLen: Int, stripStackFrame: Bool = false) -> String? {
        guard let raw else { return nil }
        var first = raw.components(separatedBy: .newlines).first ?? raw
        if stripStackFrame { first = removeStackFrame(first) }
        let cleaned = first.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.map(String.init).joined()
            .replacingOccurrences(of: "\u{2014}", with: " - ")
            .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty, !looksLikeJSONDump(cleaned) else { return nil }
        let lower = cleaned.lowercased()
        guard !metaTokens.contains(where: { lower.contains($0) }), !hasSecretValue(cleaned) else { return nil }
        return cleaned.count <= maxLen ? cleaned : "\(String(cleaned.prefix(maxLen - 1)).trimmingCharacters(in: .whitespaces))…"
    }
}

/// Resource link returned in `dynamic_tool` output blocks (`itemDetail.ts:25-46`).
public struct ThreadWorkItemOutputLink: Identifiable, Sendable, Equatable, Hashable {
    public let uri: String
    public let name: String
    public var id: String { "\(uri)\u{0}\(name)" }
    public init(uri: String, name: String) { self.uri = uri; self.name = name }
}

/// Image extracted from lazy `get_turn_item` output (base64 raster block or attachment ref).
public enum ThreadWorkItemOutputImage: Identifiable, Sendable, Equatable, Hashable {
    case base64(id: String, mimeType: String, data: Data)
    case attachment(ThreadScreenCellImage)
    public var id: String { switch self { case .base64(let id, _, _): id; case .attachment(let img): img.attachmentID } }
}

/// Full parsed payload returned from lazy `get_turn_item` fetch for an expanded work-log row.
public struct ThreadWorkItemFetchedDetail: Sendable, Equatable {
    public let callText: String?
    public let outputText: String?
    public let links: [ThreadWorkItemOutputLink]
    public let images: [ThreadWorkItemOutputImage]
    public let screenCell: ThreadScreenCellData?
    public let exitCode: Int?

    public init(
        callText: String? = nil, outputText: String? = nil, links: [ThreadWorkItemOutputLink] = [],
        images: [ThreadWorkItemOutputImage] = [], screenCell: ThreadScreenCellData? = nil, exitCode: Int? = nil
    ) {
        self.callText = callText; self.outputText = outputText; self.links = links
        self.images = images; self.screenCell = screenCell; self.exitCode = exitCode
    }

    public var hasRenderableContent: Bool {
        let hasCall = !(callText?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        let hasOut = !(outputText?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        return hasCall || hasOut || !links.isEmpty || !images.isEmpty || (screenCell?.canExpand == true) || (exitCode ?? 0) != 0
    }
}

