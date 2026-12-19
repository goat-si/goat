import Foundation

public enum ThreadMessageRole: String, Sendable, Equatable, Codable {
    case user
    case assistant
    case tool
    case system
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

    public init(
        decisionID: String,
        title: String,
        summary: String,
        requiresBiometricApproval: Bool,
        resolutionLabel: String? = nil,
        options: [ThreadApprovalOption] = [],
        canRespond: Bool = true
    ) {
        self.decisionID = decisionID
        self.title = title
        self.summary = summary
        self.requiresBiometricApproval = requiresBiometricApproval
        self.resolutionLabel = resolutionLabel
        self.options = options
        self.canRespond = canRespond
    }
}

/// One offered answer (RN `OrchestrationV2UserInputQuestion.options[]`, `packages/contracts/src/orchestrationV2.ts:1170-1186`).
public struct ThreadUserInputOption: Sendable, Equatable, Hashable {
    public let label: String
    /// What the answer sends; nil sends the trimmed label (RN `option.value ?? option.label.trim()`).
    public let value: String?
    public let description: String?

    public init(label: String, value: String? = nil, description: String? = nil) {
        self.label = label
        self.value = value
        self.description = description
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
    /// When the host created the message (live client: the item's `created_at_ms`). RN's user footer shows it.
    public let createdAt: Date?
    /// When the host last updated the message (live client: `updated_at_ms`). RN's assistant footer shows it.
    public let updatedAt: Date?
    /// A message the phone made itself shows its state in place of a time ("Sending…", "Now"); never a host value.
    public let localTime: ThreadMessageLocalTime?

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
        askRequest: ThreadAskRequestCard? = nil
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
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.localTime = localTime
    }

    /// A copy with some fields changed; every other field, the times included, carries over.
    public func replacing(
        body: String? = nil,
        isStreaming: Bool? = nil,
        inlineApproval: ThreadInlineApprovalCard?? = nil,
        askRequest: ThreadAskRequestCard?? = nil
    ) -> ThreadMessageItem {
        ThreadMessageItem(
            id: id, role: role, authorLabel: authorLabel, body: body ?? self.body, timestampLabel: timestampLabel,
            isStreaming: isStreaming ?? self.isStreaming, createdAt: createdAt, updatedAt: updatedAt, localTime: localTime,
            toolCalls: toolCalls, diffPreview: diffPreview,
            inlineApproval: inlineApproval ?? self.inlineApproval, askRequest: askRequest ?? self.askRequest
        )
    }
}

/// The state a message the phone made itself shows in place of a time.
public enum ThreadMessageLocalTime: Sendable, Equatable, Hashable {
    /// The user's message is on its way to the host.
    case sending
    /// The reply the phone started streaming has no host time yet.
    case now

    public var label: String {
        switch self {
        case .sending: "Sending…"
        case .now: "Now"
        }
    }
}

public enum ReasoningEffortLevel: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case low = "Low"
    case medium = "Medium"
    case high = "High"
    case max = "Max"

    public var id: String { rawValue }
}

public enum ComposerRuntimeMode: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    /// RN `apps/mobile/src/features/threads/thread-settings-options.ts:8-12` (65516bca12).
    case approvalRequired = "approval-required"
    /// RN `thread-settings-options.ts:13-17`.
    case autoAcceptEdits = "auto-accept-edits"
    /// RN `thread-settings-options.ts:18-22`.
    case auto = "auto"
    /// RN `thread-settings-options.ts:23-27`.
    case fullAccess = "full-access"

    public var id: String { rawValue }

    /// RN `packages/contracts/src/providerPolicy.ts:31` `DEFAULT_RUNTIME_MODE`.
    public static let defaultMode: ComposerRuntimeMode = .fullAccess

    /// Row title. Order is `ComposerRuntimeMode.allCases`, matching `RUNTIME_MODE_CHOICES`.
    public var label: String {
        switch self {
        case .approvalRequired: return "Supervised"
        case .autoAcceptEdits: return "Auto-accept edits"
        case .auto: return "Auto"
        case .fullAccess: return "Full access"
        }
    }

    /// Row description (`thread-settings-options.ts:11-26`).
    public var detail: String {
        switch self {
        case .approvalRequired: return "Ask before commands and file changes."
        case .autoAcceptEdits: return "Auto-approve edits, ask before other actions."
        case .auto: return "Supported providers approve routine actions; others still ask."
        case .fullAccess: return "Allow commands and edits without prompts."
        }
    }
}

/// RN `packages/contracts/src/providerPolicy.ts:34` `ProviderInteractionMode` (`default` / `plan`).
public enum ComposerInteractionMode: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    /// RN `ThreadSettingsControls.tsx:230` Build row. Wire id is `default` (`providerPolicy.ts:35`).
    case build = "default"
    /// RN `ThreadSettingsControls.tsx:231` Plan row. Wire id is `plan`.
    case plan = "plan"

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .build: return "Build"
        case .plan: return "Plan"
        }
    }
}

/// RN `packages/goat2-client/src/planMode.ts:7` `PLAN_MODE_ENABLED`.
public enum ComposerPlanMode {
    public static let isEnabled = false
}

/// RN `packages/contracts/src/model.ts:16-20` `ProviderOptionChoice`.
public struct ProviderOptionChoice: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let description: String?
    public let isDefault: Bool

    public init(id: String, label: String, description: String? = nil, isDefault: Bool = false) {
        self.id = id
        self.label = label
        self.description = description
        self.isDefault = isDefault
    }
}

/// RN `packages/contracts/src/model.ts:33` select `role: "reasoning"`.
public enum ProviderOptionRole: String, Sendable, Equatable, Hashable, Codable {
    case reasoning
}

/// RN `packages/contracts/src/model.ts:27-42` select or boolean descriptor body.
public enum ProviderOptionKind: Sendable, Equatable, Hashable {
    case select(options: [ProviderOptionChoice], currentValue: String?, promptInjectedValues: [String])
    case boolean(currentValue: Bool?)
}

/// RN `packages/contracts/src/model.ts:10-44` `ProviderOptionDescriptor`, including select `role`.
public struct ProviderOptionDescriptor: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let description: String?
    public let kind: ProviderOptionKind
    public let role: ProviderOptionRole?

    public init(
        id: String,
        label: String,
        description: String? = nil,
        kind: ProviderOptionKind,
        role: ProviderOptionRole? = nil
    ) {
        self.id = id
        self.label = label
        self.description = description
        self.kind = kind
        self.role = role
    }

    public static func select(
        id: String,
        label: String,
        description: String? = nil,
        options: [ProviderOptionChoice],
        currentValue: String? = nil,
        promptInjectedValues: [String] = [],
        role: ProviderOptionRole? = nil
    ) -> ProviderOptionDescriptor {
        ProviderOptionDescriptor(
            id: id,
            label: label,
            description: description,
            kind: .select(options: options, currentValue: currentValue, promptInjectedValues: promptInjectedValues),
            role: role
        )
    }

    public static func boolean(
        id: String,
        label: String,
        description: String? = nil,
        currentValue: Bool? = nil
    ) -> ProviderOptionDescriptor {
        ProviderOptionDescriptor(
            id: id,
            label: label,
            description: description,
            kind: .boolean(currentValue: currentValue)
        )
    }
}

/// RN `packages/contracts/src/model.ts:45-52` `ProviderOptionSelection` value.
public enum ProviderOptionValue: Sendable, Equatable, Hashable {
    case string(String)
    case bool(Bool)
}

/// RN `packages/contracts/src/model.ts:54-57` `ProviderOptionSelection`.
public struct ProviderOptionSelection: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let value: ProviderOptionValue

    public init(id: String, value: ProviderOptionValue) {
        self.id = id
        self.value = value
    }
}

public struct ComposerModelOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let displayName: String
    public let providerLabel: String
    public let supportsReasoningEffort: Bool
    /// RN `packages/contracts/src/model.ts:130` `optionDescriptors`. Empty until the host reports them.
    public let optionDescriptors: [ProviderOptionDescriptor]
    /// RN `apps/mobile/src/lib/modelOptions.ts:44`. Empty means every runtime row (`thread-settings-options.ts:32-35`).
    public let supportedRuntimeModes: [ComposerRuntimeMode]
    /// RN `ServerProviderEntry.showInteractionModeToggle`, projected onto the model the picker is showing.
    public let showsInteractionModeToggle: Bool

    public init(
        id: String,
        displayName: String,
        providerLabel: String,
        supportsReasoningEffort: Bool = true,
        optionDescriptors: [ProviderOptionDescriptor] = [],
        supportedRuntimeModes: [ComposerRuntimeMode] = [],
        showsInteractionModeToggle: Bool = false
    ) {
        self.id = id
        self.displayName = displayName
        self.providerLabel = providerLabel
        self.supportsReasoningEffort = supportsReasoningEffort
        self.optionDescriptors = optionDescriptors
        self.supportedRuntimeModes = supportedRuntimeModes
        self.showsInteractionModeToggle = showsInteractionModeToggle
    }
}

public struct ComposerConfiguration: Sendable, Equatable, Hashable {
    public var modelID: String
    public var modelLabel: String
    public var effort: ReasoningEffortLevel
    public var runtimeMode: ComposerRuntimeMode
    public var interactionMode: ComposerInteractionMode
    public var optionSelections: [ProviderOptionSelection]

    public init(
        modelID: String = "default",
        modelLabel: String = "Default",
        effort: ReasoningEffortLevel = .high,
        runtimeMode: ComposerRuntimeMode = .fullAccess,
        interactionMode: ComposerInteractionMode = .build,
        optionSelections: [ProviderOptionSelection] = []
    ) {
        self.modelID = modelID
        self.modelLabel = modelLabel
        self.effort = effort
        self.runtimeMode = runtimeMode
        self.interactionMode = interactionMode
        self.optionSelections = optionSelections
    }
}

public struct ComposerAttachmentItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let fileName: String
    public let mimeType: String
    public let sizeLabel: String
    public let localURI: String

    public init(
        id: String,
        fileName: String,
        mimeType: String,
        sizeLabel: String,
        localURI: String
    ) {
        self.id = id
        self.fileName = fileName
        self.mimeType = mimeType
        self.sizeLabel = sizeLabel
        self.localURI = localURI
    }
}

public enum ComposerAutocompleteTrigger: String, Sendable, Equatable, Hashable {
    case mention = "@"
    case slash = "/"
}

public struct ComposerAutocompleteItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let trigger: ComposerAutocompleteTrigger
    public let insertText: String
    public let title: String
    public let subtitle: String
    public let sfSymbol: String

    public init(
        id: String,
        trigger: ComposerAutocompleteTrigger,
        insertText: String,
        title: String,
        subtitle: String,
        sfSymbol: String
    ) {
        self.id = id
        self.trigger = trigger
        self.insertText = insertText
        self.title = title
        self.subtitle = subtitle
        self.sfSymbol = sfSymbol
    }
}

public enum OutboxEntryStatus: Sendable, Equatable, Hashable {
    case queued
    case sending
    case failed(String)
}

public struct OutboxMessageEntry: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let threadID: String
    public let text: String
    public let attachments: [ComposerAttachmentItem]
    public let createdLabel: String
    public let status: OutboxEntryStatus

    public init(
        id: String,
        threadID: String,
        text: String,
        attachments: [ComposerAttachmentItem] = [],
        createdLabel: String = "Queued",
        status: OutboxEntryStatus = .queued
    ) {
        self.id = id
        self.threadID = threadID
        self.text = text
        self.attachments = attachments
        self.createdLabel = createdLabel
        self.status = status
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

    public init(
        query: String = "",
        machineID: String? = nil,
        runState: ThreadRunState? = nil,
        runStates: Set<ThreadRunState>? = nil,
        ownedAgentsOnly: Bool = false,
        includeArchived: Bool = false,
        cursor: String? = nil,
        limit: Int = 20
    ) {
        self.query = query
        self.machineID = machineID
        self.runState = runState
        self.runStates = runStates
        self.ownedAgentsOnly = ownedAgentsOnly
        self.includeArchived = includeArchived
        self.cursor = cursor
        self.limit = limit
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
        workspaceRoot: String? = nil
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
    }
}
