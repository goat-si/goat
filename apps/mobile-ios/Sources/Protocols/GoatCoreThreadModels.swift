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
    public let timestampLabel: String
    public let isStreaming: Bool
    public let toolCalls: [ThreadToolCallCard]
    public let diffPreview: ThreadDiffPreview?
    public let inlineApproval: ThreadInlineApprovalCard?
    public let askRequest: ThreadAskRequestCard?

    public init(
        id: String,
        role: ThreadMessageRole,
        authorLabel: String,
        body: String,
        timestampLabel: String,
        isStreaming: Bool,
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
    }
}

public enum ReasoningEffortLevel: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case low = "Low"
    case medium = "Medium"
    case high = "High"
    case max = "Max"

    public var id: String { rawValue }
}

public enum AgentExecutionMode: String, CaseIterable, Identifiable, Sendable, Equatable, Codable {
    case auto = "Auto"
    case plan = "Plan"
    case ask = "Ask"

    public var id: String { rawValue }

    public var subtitle: String {
        switch self {
        case .auto:
            return "Run approved tools directly"
        case .plan:
            return "Draft plan before editing files"
        case .ask:
            return "Confirm each edit and command"
        }
    }
}

public struct ComposerModelOption: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let displayName: String
    public let providerLabel: String
    public let supportsReasoningEffort: Bool

    public init(
        id: String,
        displayName: String,
        providerLabel: String,
        supportsReasoningEffort: Bool = true
    ) {
        self.id = id
        self.displayName = displayName
        self.providerLabel = providerLabel
        self.supportsReasoningEffort = supportsReasoningEffort
    }
}

public struct ComposerConfiguration: Sendable, Equatable, Hashable {
    public var modelID: String
    public var modelLabel: String
    public var effort: ReasoningEffortLevel
    public var mode: AgentExecutionMode

    public init(
        modelID: String = "default",
        modelLabel: String = "Default",
        effort: ReasoningEffortLevel = .high,
        mode: AgentExecutionMode = .auto
    ) {
        self.modelID = modelID
        self.modelLabel = modelLabel
        self.effort = effort
        self.mode = mode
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
    /// Turn items in feed order with run state; nil when the core sends only `messages` (work-log feed lane s7).
    public let feed: ThreadFeedSource?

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
        feed: ThreadFeedSource? = nil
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
        self.feed = feed
    }
}
