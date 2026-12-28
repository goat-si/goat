import Foundation

/// Host-projected child counts from `ThreadCard.children` (`crates/goat2-contracts/src/card.rs:302`).
public struct ThreadChildCounts: Sendable, Equatable, Hashable, Codable {
    public let running: Int
    public let total: Int
    public let needsYou: Int
    public let failed: Int
    public let done: Int
    /// The counts of the coordinator's group from a host that reports groups. They cover threads the phone does not hold.
    public var group: LaunchedGroupCounts?
    /// The groups that were added up for `group`, so a read ends where the numbers on screen end. They are not saved.
    var counted: [CountedGroup] = []

    private enum CodingKeys: String, CodingKey { case running, total, needsYou, failed, done, group }

    public static let zero = ThreadChildCounts()

    public init(
        running: Int = 0,
        total: Int = 0,
        needsYou: Int = 0,
        failed: Int = 0,
        done: Int = 0
    ) {
        self.running = max(0, running)
        self.total = max(0, total)
        self.needsYou = max(0, needsYou)
        self.failed = max(0, failed)
        self.done = max(0, done)
    }
}

/// Wire `ThreadCard.launchedBy` (`crates/goat2-contracts/src/mcp_ops/launch.rs:297`).
public struct ThreadLaunchOrigin: Sendable, Equatable, Hashable, Codable {
    public let kind: String
    public let threadID: String
    /// Launcher machine/environment ID when launched across machines; nil when on the same machine as the child.
    public let environmentID: String?
    public let via: String?
    public let workKind: String?

    public init(
        kind: String,
        threadID: String,
        environmentID: String? = nil,
        via: String? = nil,
        workKind: String? = nil
    ) {
        self.kind = kind
        self.threadID = threadID
        self.environmentID = environmentID
        self.via = via
        self.workKind = workKind
    }
}

/// Sidebar-only display parent override from `ThreadCard.organizedParentThreadId` (`card.rs:765`).
public enum ThreadOrganizedParentOverride: Sendable, Equatable, Hashable, Codable {
    /// Key omitted on wire: follow natural launch lineage.
    case unspecified
    /// Key explicitly `null` on wire: forced top-level row.
    case detached
    /// Key set to a raw thread ID on wire: grouped under that thread on the same machine.
    case parent(String)
}

public enum ThreadMessageRole: String, Sendable, Equatable, Codable {
    case user
    case assistant
    case tool
    case system
}

/// Sender attribution for user-originated / scheduled / agent-relayed thread inputs
/// (RN `resolveUserMessagePresentation`, `packages/client-runtime/src/userMessage.ts`).
public enum ThreadInputAttribution: String, Sendable, Equatable, Hashable, Codable {
    case human
    case automation
    case agent
}

public enum ToolCallStatus: String, Sendable, Equatable, Codable {
    case running
    case succeeded
    case failed
}

public struct ThreadToolCallCard: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let toolName: String
    public let status: ToolCallStatus
    public let durationLabel: String
    public let argumentsPreview: String
    public let outputPreview: String

    public init(
        id: String,
        toolName: String,
        status: ToolCallStatus,
        durationLabel: String,
        argumentsPreview: String,
        outputPreview: String
    ) {
        self.id = id
        self.toolName = toolName
        self.status = status
        self.durationLabel = durationLabel
        self.argumentsPreview = argumentsPreview
        self.outputPreview = outputPreview
    }
}

public struct ThreadDiffPreview: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let filePath: String
    public let additions: Int
    public let deletions: Int
    public let unifiedDiff: String

    public init(
        id: String,
        filePath: String,
        additions: Int,
        deletions: Int,
        unifiedDiff: String
    ) {
        self.id = id
        self.filePath = filePath
        self.additions = additions
        self.deletions = deletions
        self.unifiedDiff = unifiedDiff
    }
}

public struct ThreadInlineApprovalCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let title: String
    public let summary: String
    public let requiresBiometricApproval: Bool
    public let resolutionLabel: String?
    /// The provider's choices; empty means RN's fallback for the kind of request (s7 hook, TICKET-10).
    public let options: [ThreadApprovalOption]
    /// False when the provider process behind the request is gone (RN `responseCapability !== "live"`).
    public let canRespond: Bool
    /// True when a decline can carry the person's words to the agent (RN `supportsFeedback`).
    public let supportsFeedback: Bool
    /// A code cell approval allows this exact call only (RN `singleCallApprovalOptions`, `threadProjection.ts:249-262`).
    public let singleCallOnly: Bool
    /// The call inside a script that waits, when a script asks.
    var codeCell: ThreadCodeCellApproval?

    public init(
        decisionID: String,
        title: String,
        summary: String,
        requiresBiometricApproval: Bool,
        resolutionLabel: String? = nil,
        options: [ThreadApprovalOption] = [],
        canRespond: Bool = true,
        supportsFeedback: Bool = false,
        singleCallOnly: Bool = false
    ) {
        self.decisionID = decisionID
        self.title = title
        self.summary = summary
        self.requiresBiometricApproval = requiresBiometricApproval
        self.resolutionLabel = resolutionLabel
        self.options = options
        self.canRespond = canRespond
        self.supportsFeedback = supportsFeedback
        self.singleCallOnly = singleCallOnly
    }

    /// A copy settled with `label`, keeping what the host offered.
    public func resolved(_ label: String) -> ThreadInlineApprovalCard {
        var card = ThreadInlineApprovalCard(
            decisionID: decisionID, title: title, summary: summary, requiresBiometricApproval: requiresBiometricApproval,
            resolutionLabel: label, options: options, canRespond: canRespond, supportsFeedback: supportsFeedback,
            singleCallOnly: singleCallOnly
        )
        card.codeCell = codeCell
        return card
    }
}

/// One offered answer (RN `OrchestrationV2UserInputQuestion.options[]`, `packages/contracts/src/orchestrationV2.ts:1170-1186`).
public struct ThreadUserInputOption: Sendable, Equatable, Hashable {
    public let label: String
    /// What the answer sends; nil sends the trimmed label (RN `option.value ?? option.label.trim()`).
    public let value: String?
    public let description: String?
    /// Markdown shown under the option (RN `option.preview`, `PendingUserInputBody.tsx:194-204`).
    public let preview: String?

    public init(label: String, value: String? = nil, description: String? = nil, preview: String? = nil) {
        self.label = label
        self.value = value
        self.description = description
        self.preview = preview
    }

    /// The value a choice of this option submits.
    public var submitValue: String { value ?? label.trimmingCharacters(in: .whitespacesAndNewlines) }
}

/// One question of a request (RN `OrchestrationV2UserInputQuestion`).
public struct ThreadUserInputQuestion: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let header: String
    public let question: String
    public let options: [ThreadUserInputOption]
    public let multiSelect: Bool
    public let allowCustomAnswer: Bool
    /// False lets the request go without this answer; nil and true need one (RN `required`).
    public let required: Bool
    /// Text the answer field starts with (RN `initialAnswer`): the user edits it, and what is sent keeps its exact
    /// whitespace, an emptied field included.
    public let initialAnswer: String?

    public init(
        id: String,
        header: String,
        question: String,
        options: [ThreadUserInputOption],
        multiSelect: Bool = false,
        allowCustomAnswer: Bool = true,
        required: Bool = true,
        initialAnswer: String? = nil
    ) {
        self.id = id
        self.header = header
        self.question = question
        self.options = options
        self.multiSelect = multiSelect
        self.allowCustomAnswer = allowCustomAnswer
        self.required = required
        self.initialAnswer = initialAnswer
    }
}

/// The answer to one question as the host's `runtime-request.respond` carries it: a single choice or typed text is
/// a string, a multi-select is an array (RN `PendingUserInputAnswer = string | string[]`,
/// `packages/goat2-client/src/shared/userInputDraft.ts:17`).
public enum ThreadUserInputAnswer: Sendable, Equatable, Hashable {
    case text(String)
    case choices([String])
}

public struct ThreadAskRequestCard: Sendable, Equatable, Hashable {
    public let decisionID: String
    public let questions: [ThreadUserInputQuestion]
    /// RN `ThreadPendingUserInput.dismissible`: the card offers "Dismiss without answering".
    public let dismissible: Bool
    /// False when the provider process behind the request is gone (RN `responseCapability === "not_resumable"`).
    public let canRespond: Bool
    public let answeredText: String?

    /// A request with RN's full question shape.
    public init(
        decisionID: String,
        questions: [ThreadUserInputQuestion],
        dismissible: Bool = false,
        canRespond: Bool = true,
        answeredText: String? = nil
    ) {
        self.decisionID = decisionID
        self.questions = questions
        self.dismissible = dismissible
        self.canRespond = canRespond
        self.answeredText = answeredText
    }

    /// One question whose options send their labels (the shape this model had before it carried several questions).
    public init(
        decisionID: String,
        question: String,
        options: [String],
        allowCustomAnswer: Bool = true,
        answeredText: String? = nil
    ) {
        self.init(
            decisionID: decisionID,
            questions: [ThreadUserInputQuestion(
                id: decisionID,
                header: "",
                question: question,
                options: options.map { ThreadUserInputOption(label: $0) },
                allowCustomAnswer: allowCustomAnswer
            )],
            answeredText: answeredText
        )
    }

    /// The first question's text, for readers of the single-question shape.
    public var question: String { questions.first?.question ?? "" }
    /// The first question's option labels, for readers of the single-question shape.
    public var options: [String] { questions.first?.options.map(\.label) ?? [] }
    /// Whether the first question takes typed text, for readers of the single-question shape.
    public var allowCustomAnswer: Bool { questions.first?.allowCustomAnswer ?? false }

    /// A copy marked answered.
    public func answered(_ text: String) -> ThreadAskRequestCard {
        ThreadAskRequestCard(decisionID: decisionID, questions: questions, dismissible: dismissible, canRespond: canRespond, answeredText: text)
    }
}

public struct ThreadMessageItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let role: ThreadMessageRole
    public let authorLabel: String
    public let body: String
    /// Not shown in the feed: the footer formats `createdAt` / `updatedAt` itself, as RN does
    /// (`thread-feed/renderMessageEntry.tsx:80`). Kept for other surfaces that still pass a worded time.
    public let timestampLabel: String
    public let isStreaming: Bool
    public let toolCalls: [ThreadToolCallCard]
    public let diffPreview: ThreadDiffPreview?
    public let inlineApproval: ThreadInlineApprovalCard?
    public let askRequest: ThreadAskRequestCard?
    public let secretRequest: ThreadSecretRequestCard?
    public let humanHandoff: ThreadHumanHandoffCard?
    public let usageLimitRecovery: ThreadUsageLimitRecoveryCard?
    public let proposedPlan: ThreadProposedPlanCard?
    /// Sent attachments on the message (RN `ChatAttachment[]`, `packages/contracts/src/chatAttachment.ts:148-206`).
    public internal(set) var attachments: [ThreadMessageAttachment]
    public let inlineAttachmentIDs: Set<String>
    /// When the host created the message (live client: the item's `created_at_ms`). RN's user footer shows it.
    public internal(set) var createdAt: Date?
    /// When the host last updated the message (live client: `updated_at_ms`). RN's assistant footer shows it.
    public internal(set) var updatedAt: Date?
    /// A message the phone made itself shows its state in place of a time ("Sending…", "Now"); never a host value.
    public let localTime: ThreadMessageLocalTime?
    /// Origin attribution for input messages (`.human`, `.automation`, `.agent`); nil when unset/non-input.
    public let inputAttribution: ThreadInputAttribution?
    /// Owning scheduled task ID when triggered by an automation routine (RN `scheduledTaskId`).
    public let scheduledTaskId: String?
    /// Whether this message steered a running turn, or a steer cut this reply off; nil for every other message.
    public let steer: ThreadMessageSteer?
    /// The ID the message left its phone or computer with. The host's log line carries it back, so a message this phone sent is
    /// found again whatever ID the host gave it.
    public internal(set) var clientRequestID: String?
    /// The feed row a message sent from this screen got at first. It keeps that row when the host's copy takes its place.
    var sentRowID: String?
    /// The thread the host recorded as this input's sender. The message text never supplies it.
    public var senderThreadID: String?
    /// Set on the input of a turn that the end of background work started.
    var wake: ThreadWakeTrigger?
    /// The host's own ID of this message, read from its log line. A quote names the message by it. Nil when the line has none.
    public internal(set) var hostMessageID: String?
    /// The message a person quoted with this one.
    public internal(set) var quote: GoatQuotedMessage?

    public init(
        id: String,
        role: ThreadMessageRole,
        authorLabel: String,
        body: String,
        timestampLabel: String,
        isStreaming: Bool,
        createdAt: Date? = nil,
        updatedAt: Date? = nil,
        localTime: ThreadMessageLocalTime? = nil,
        toolCalls: [ThreadToolCallCard] = [],
        diffPreview: ThreadDiffPreview? = nil,
        inlineApproval: ThreadInlineApprovalCard? = nil,
        askRequest: ThreadAskRequestCard? = nil,
        secretRequest: ThreadSecretRequestCard? = nil,
        humanHandoff: ThreadHumanHandoffCard? = nil,
        usageLimitRecovery: ThreadUsageLimitRecoveryCard? = nil,
        proposedPlan: ThreadProposedPlanCard? = nil,
        attachments: [ThreadMessageAttachment] = [],
        inlineAttachmentIDs: Set<String> = [],
        inputAttribution: ThreadInputAttribution? = nil,
        scheduledTaskId: String? = nil,
        steer: ThreadMessageSteer? = nil
    ) {
        self.id = id
        self.role = role
        self.authorLabel = authorLabel
        self.body = body
        self.timestampLabel = timestampLabel
        self.isStreaming = isStreaming
        self.toolCalls = toolCalls
        self.diffPreview = diffPreview
        self.inlineApproval = inlineApproval
        self.askRequest = askRequest
        self.secretRequest = secretRequest
        self.humanHandoff = humanHandoff
        self.usageLimitRecovery = usageLimitRecovery
        self.proposedPlan = proposedPlan
        self.attachments = attachments
        self.inlineAttachmentIDs = inlineAttachmentIDs
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.localTime = localTime
        self.inputAttribution = inputAttribution
        self.scheduledTaskId = scheduledTaskId
        self.steer = steer
    }

    /// A copy with some fields changed; every other field, the times included, carries over.
    public func replacing(
        body: String? = nil,
        isStreaming: Bool? = nil,
        inlineApproval: ThreadInlineApprovalCard?? = nil,
        askRequest: ThreadAskRequestCard?? = nil,
        secretRequest: ThreadSecretRequestCard?? = nil,
        humanHandoff: ThreadHumanHandoffCard?? = nil,
        usageLimitRecovery: ThreadUsageLimitRecoveryCard?? = nil,
        proposedPlan: ThreadProposedPlanCard?? = nil,
        steer: ThreadMessageSteer?? = nil
    ) -> ThreadMessageItem {
        var copy = ThreadMessageItem(
            id: id, role: role, authorLabel: authorLabel, body: body ?? self.body, timestampLabel: timestampLabel,
            isStreaming: isStreaming ?? self.isStreaming, createdAt: createdAt, updatedAt: updatedAt, localTime: localTime,
            toolCalls: toolCalls, diffPreview: diffPreview,
            inlineApproval: inlineApproval ?? self.inlineApproval,
            askRequest: askRequest ?? self.askRequest,
            secretRequest: secretRequest ?? self.secretRequest,
            humanHandoff: humanHandoff ?? self.humanHandoff,
            usageLimitRecovery: usageLimitRecovery ?? self.usageLimitRecovery,
            proposedPlan: proposedPlan ?? self.proposedPlan,
            attachments: attachments, inlineAttachmentIDs: inlineAttachmentIDs,
            inputAttribution: inputAttribution, scheduledTaskId: scheduledTaskId, steer: steer ?? self.steer
        )
        copy.clientRequestID = clientRequestID
        copy.sentRowID = sentRowID
        copy.senderThreadID = senderThreadID
        copy.wake = wake
        copy.hostMessageID = hostMessageID
        copy.quote = quote
        return copy
    }

    func sent(byThread threadID: String?) -> ThreadMessageItem {
        var copy = self
        copy.senderThreadID = threadID
        return copy
    }
}

/// The state a message the phone made itself shows in place of a time.
public enum ThreadMessageLocalTime: Sendable, Equatable, Hashable {
    /// The user's message is on its way to the host.
    case sending
    /// The reply the phone started streaming has no host time yet.
    case now
    /// A message waiting in the outbox (RN renderMessageEntry.tsx:550-551, 584-585): "Pending" or its time.
    case queued(OutboxMessageEntry)

    /// The host does not have the message's files yet.
    var isOnPhone: Bool { if case .now = self { false } else { true } }

    public var label: String {
        switch self {
        case .sending: ThreadDetailCopy.sending()
        case .now: ThreadDetailCopy.now()
        case .queued(let entry): QueuedMessagePresentation.statusLabel(for: entry, acknowledged: false)
        }
    }
}

public struct ThreadSearchQuery: Sendable, Equatable {
    public let query: String
    public let machineID: String?
    public let runState: ThreadRunState?
    public let runStates: Set<ThreadRunState>?
    public let ownedAgentsOnly: Bool
    public let includeArchived: Bool
    public let cursor: String?
    public let limit: Int
    /// When `true`, filters to top-level browse roots before paging/counting (excludes folded launched children,
    /// hidden subagents, and side chats). Kept `false` by default for search and archive queries.
    public var rootOnly: Bool

    public init(
        query: String = "",
        machineID: String? = nil,
        runState: ThreadRunState? = nil,
        runStates: Set<ThreadRunState>? = nil,
        ownedAgentsOnly: Bool = false,
        includeArchived: Bool = false,
        cursor: String? = nil,
        limit: Int = 20,
        rootOnly: Bool = false
    ) {
        self.query = query
        self.machineID = machineID
        self.runState = runState
        self.runStates = runStates
        self.ownedAgentsOnly = ownedAgentsOnly
        self.includeArchived = includeArchived
        self.cursor = cursor
        self.limit = limit
        self.rootOnly = rootOnly
    }
}

public struct ThreadPageResult: Sendable, Equatable {
    public let items: [ThreadSummary]
    public let nextCursor: String?
    public let hasMore: Bool
    public let totalCount: Int

    public init(
        items: [ThreadSummary],
        nextCursor: String?,
        hasMore: Bool,
        totalCount: Int
    ) {
        self.items = items
        self.nextCursor = nextCursor
        self.hasMore = hasMore
        self.totalCount = totalCount
    }
}

public struct ThreadDetailSnapshot: Sendable, Equatable {
    public let summary: ThreadSummary
    public let messages: [ThreadMessageItem]
    public let activeModelLabel: String
    public let composerConfig: ComposerConfiguration
    public let availableModels: [ComposerModelOption]
    public let autocompleteItems: [ComposerAutocompleteItem]
    public let outboxEntries: [OutboxMessageEntry]
    public let isStreamingActive: Bool
    public let isMachineOffline: Bool
    public let runState: ComposerRunState
    public let connection: ComposerConnectionState
    /// Whether the open approval accepts decline feedback (RN `supportsFeedback`); nil when the host does not say.
    public let pendingApprovalSupportsFeedback: Bool?
    public let attachmentCapabilities: ComposerAttachmentCapabilities
    public let providerSlashCommands: [ComposerProviderSlashCommand]
    /// RN side chat eligibility: an operable existing thread that is not itself a side chat or subagent
    /// (use-composer-command-menu.ts:228-245, sideChatCommand.ts:10-22).
    public let sideChatAllowed: Bool
    /// Turn items in feed order with run state; nil when the core sends only `messages` (work-log feed lane s7).
    public let feed: ThreadFeedSource?
    /// The thread's workspace root (live client: the thread's working directory). The feed resolves relative paths against
    /// it for Copy full path and Copy relative path (RN `workspaceRoot`, `features/threads/fileChipMenu.ts:28-47`); nil
    /// when the client does not know it.
    public let workspaceRoot: String?
    /// True when the host reported earlier log lines (`HostFrame::Page.hasMore`) before `oldestHistorySeq`.
    public let hasMoreHistory: Bool
    /// Lowest `seq` currently loaded into this snapshot; passed as `before` to `read_page` when scrolling up.
    public let oldestHistorySeq: UInt64?
    /// Host-queued inputs from `checkpoint.fold.queuedInputs` eligible for `reorder_queued` / `promote_to_steer`.
    public let hostQueuedInputs: [ThreadQueuedInputSummary]
    /// Monotonic host queue revision from `checkpoint.card.queueRevision` used for CAS `expectedQueueRevision`.
    public let hostQueueRevision: UInt64?
    /// Active unowned Codex native turn ID holding a queued start (`checkpoint.card.startHold.nativeTurnId`).
    public let heldNativeTurnID: String?
    /// Open unconfirmed-message resend holds from `checkpoint.fold.openRequests(kind: "resend")` + `heldInputs`
    /// and live `request.opened(kind: "resend")` / `request.resolved` lines.
    public let openResendRequests: [ThreadResendRequestCard]

    public init(
        summary: ThreadSummary,
        messages: [ThreadMessageItem],
        activeModelLabel: String,
        composerConfig: ComposerConfiguration? = nil,
        availableModels: [ComposerModelOption] = [],
        autocompleteItems: [ComposerAutocompleteItem] = [],
        outboxEntries: [OutboxMessageEntry] = [],
        isStreamingActive: Bool = false,
        isMachineOffline: Bool = false,
        runState: ComposerRunState? = nil,
        connection: ComposerConnectionState? = nil,
        pendingApprovalSupportsFeedback: Bool? = nil,
        attachmentCapabilities: ComposerAttachmentCapabilities = ComposerAttachmentCapabilities(),
        providerSlashCommands: [ComposerProviderSlashCommand] = [],
        sideChatAllowed: Bool = false,
        feed: ThreadFeedSource? = nil,
        workspaceRoot: String? = nil,
        hasMoreHistory: Bool = false,
        oldestHistorySeq: UInt64? = nil,
        hostQueuedInputs: [ThreadQueuedInputSummary] = [],
        hostQueueRevision: UInt64? = nil,
        heldNativeTurnID: String? = nil,
        openResendRequests: [ThreadResendRequestCard] = []
    ) {
        self.summary = summary
        self.messages = messages
        self.activeModelLabel = activeModelLabel
        self.composerConfig = composerConfig ?? ComposerConfiguration(modelLabel: activeModelLabel)
        self.availableModels = availableModels
        self.autocompleteItems = autocompleteItems
        self.outboxEntries = outboxEntries
        self.isStreamingActive = isStreamingActive
        self.isMachineOffline = isMachineOffline
        self.runState = runState ?? (isStreamingActive ? .running : .idle)
        self.connection = connection ?? (isMachineOffline ? ComposerConnectionState(phase: .offline) : .connected)
        self.pendingApprovalSupportsFeedback = pendingApprovalSupportsFeedback
        self.attachmentCapabilities = attachmentCapabilities
        self.providerSlashCommands = providerSlashCommands
        self.sideChatAllowed = sideChatAllowed
        self.feed = feed
        self.workspaceRoot = workspaceRoot
        self.hasMoreHistory = hasMoreHistory
        self.oldestHistorySeq = oldestHistorySeq
        self.hostQueuedInputs = hostQueuedInputs
        self.hostQueueRevision = hostQueueRevision
        self.heldNativeTurnID = heldNativeTurnID
        self.openResendRequests = openResendRequests
    }
}
